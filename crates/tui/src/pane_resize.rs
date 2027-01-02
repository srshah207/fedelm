//! WHAT: Reusable cross-tab split-pane resize engine (hit handles, clamping, hover, drag, reset).
//! WHY:  Gives every multi-pane view one consistent drag/hover/keyboard resize contract with zero duplication.
//! FLOW: `LayoutMap` divider handles -> `PaneResizeState` events -> `PaneWidths` -> `render_handles`.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::Frame;

use crate::layout_map::LayoutMap;
use crate::theme::Theme;

pub const DEFAULT_SIDEBAR_WIDTH: u16 = 22;
pub const MIN_SIDEBAR_WIDTH: u16 = 16;
pub const MAX_SIDEBAR_WIDTH: u16 = 48;

pub const DEFAULT_INSPECTOR_WIDTH: u16 = 52;
pub const MIN_INSPECTOR_WIDTH: u16 = 30;
pub const MAX_INSPECTOR_WIDTH: u16 = 72;

pub const MIN_MAIN_WIDTH: u16 = 30;
const DOUBLE_CLICK_MAX_TICKS: u64 = 8;
const GRAB_TOLERANCE_COLS: i32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DividerId {
    SidebarMain,
    MainInspector,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResizeHandle {
    pub id: DividerId,
    pub x: u16,
    pub y_start: u16,
    pub y_end: u16,
}

impl ResizeHandle {
    #[must_use]
    pub fn contains(self, col: u16, row: u16) -> bool {
        row >= self.y_start
            && row < self.y_end
            && (i32::from(col) - i32::from(self.x)).abs() <= GRAB_TOLERANCE_COLS
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaneWidths {
    pub sidebar: u16,
    pub inspector: u16,
}

impl Default for PaneWidths {
    fn default() -> Self {
        Self {
            sidebar: DEFAULT_SIDEBAR_WIDTH,
            inspector: DEFAULT_INSPECTOR_WIDTH,
        }
    }
}

impl PaneWidths {
    /// Clamps sidebar and inspector widths for Wide 3-pane (or 2-pane) layouts while protecting `Main`.
    #[must_use]
    pub fn resolved_wide(self, total_w: u16, show_inspector: bool) -> (u16, u16) {
        if !show_inspector {
            let max_sb = total_w
                .saturating_sub(MIN_MAIN_WIDTH)
                .clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH);
            return (self.sidebar.clamp(MIN_SIDEBAR_WIDTH, max_sb), 0);
        }
        let max_sb = total_w
            .saturating_sub(MIN_MAIN_WIDTH + MIN_INSPECTOR_WIDTH)
            .clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH);
        let sidebar = self.sidebar.clamp(MIN_SIDEBAR_WIDTH, max_sb);
        let max_insp = total_w
            .saturating_sub(sidebar + MIN_MAIN_WIDTH)
            .clamp(MIN_INSPECTOR_WIDTH, MAX_INSPECTOR_WIDTH);
        let inspector = self.inspector.clamp(MIN_INSPECTOR_WIDTH, max_insp);
        (sidebar, inspector)
    }

    /// Clamps sidebar width for Medium 2-pane layouts while protecting `Main`.
    #[must_use]
    pub fn resolved_medium(self, total_w: u16) -> u16 {
        let max_sb = total_w
            .saturating_sub(MIN_MAIN_WIDTH)
            .clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH);
        self.sidebar.clamp(MIN_SIDEBAR_WIDTH, max_sb)
    }

    pub fn apply_drag(
        &mut self,
        divider: DividerId,
        col: u16,
        area_left: u16,
        area_right: u16,
        show_inspector: bool,
    ) {
        let total_w = area_right.saturating_sub(area_left);
        match divider {
            DividerId::SidebarMain => {
                let raw = col.saturating_sub(area_left);
                let reserve_insp = if show_inspector {
                    self.inspector
                        .clamp(MIN_INSPECTOR_WIDTH, MAX_INSPECTOR_WIDTH)
                } else {
                    0
                };
                let max_sb = total_w
                    .saturating_sub(MIN_MAIN_WIDTH + reserve_insp)
                    .clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH);
                self.sidebar = raw.clamp(MIN_SIDEBAR_WIDTH, max_sb);
            }
            DividerId::MainInspector => {
                let raw = area_right.saturating_sub(col);
                let max_insp = total_w
                    .saturating_sub(self.sidebar + MIN_MAIN_WIDTH)
                    .clamp(MIN_INSPECTOR_WIDTH, MAX_INSPECTOR_WIDTH);
                self.inspector = raw.clamp(MIN_INSPECTOR_WIDTH, max_insp);
            }
        }
    }

    pub fn nudge(&mut self, divider: DividerId, delta: i16, total_w: u16, show_inspector: bool) {
        match divider {
            DividerId::SidebarMain => {
                let next = (i32::from(self.sidebar) + i32::from(delta)).max(0);
                self.sidebar = u16::try_from(next).unwrap_or(MAX_SIDEBAR_WIDTH);
                let (clamped, _) = self.resolved_wide(total_w, show_inspector);
                self.sidebar = clamped;
            }
            DividerId::MainInspector => {
                let next = (i32::from(self.inspector) + i32::from(delta)).max(0);
                self.inspector = u16::try_from(next).unwrap_or(MAX_INSPECTOR_WIDTH);
                let (_, clamped) = self.resolved_wide(total_w, show_inspector);
                self.inspector = clamped;
            }
        }
    }

    pub const fn reset(&mut self, divider: DividerId) {
        match divider {
            DividerId::SidebarMain => self.sidebar = DEFAULT_SIDEBAR_WIDTH,
            DividerId::MainInspector => self.inspector = DEFAULT_INSPECTOR_WIDTH,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PaneResizeState {
    pub widths: PaneWidths,
    pub hovered: Option<DividerId>,
    pub dragging: Option<DividerId>,
    pub last_click: Option<(DividerId, u64)>,
    dragged: bool,
}

impl PaneResizeState {
    pub fn on_mouse_move(&mut self, layout_map: &LayoutMap, col: u16, row: u16) -> bool {
        let next = self
            .dragging
            .or_else(|| layout_map.hit_test_divider(col, row));
        let changed = next != self.hovered;
        self.hovered = next;
        changed
    }

    /// Captures divider press events and resets to default on rapid double-click.
    pub fn on_mouse_down(&mut self, layout_map: &LayoutMap, col: u16, row: u16, tick: u64) -> bool {
        let Some(divider) = layout_map.hit_test_divider(col, row) else {
            return false;
        };
        if let Some((prev_id, prev_tick)) = self.last_click {
            if prev_id == divider && tick.saturating_sub(prev_tick) <= DOUBLE_CLICK_MAX_TICKS {
                self.widths.reset(divider);
                self.last_click = None;
                self.dragging = None;
                self.hovered = Some(divider);
                return true;
            }
        }
        self.last_click = Some((divider, tick));
        self.dragging = Some(divider);
        self.hovered = Some(divider);
        self.dragged = false;
        true
    }

    pub fn on_mouse_drag(&mut self, area: Rect, show_inspector: bool, col: u16) -> bool {
        let Some(divider) = self.dragging else {
            return false;
        };
        self.dragged = true;
        self.widths
            .apply_drag(divider, col, area.left(), area.right(), show_inspector);
        true
    }

    pub fn on_mouse_up(&mut self) -> bool {
        if self.dragged {
            self.last_click = None;
            self.dragged = false;
        }
        self.dragging.take().is_some()
    }

    #[must_use]
    pub fn is_highlighted(&self, id: DividerId) -> bool {
        self.hovered == Some(id) || self.dragging == Some(id)
    }
}

/// Draws a bold accent grip glyph along whichever divider is currently hovered or dragged.
pub fn render_handles(
    frame: &mut Frame<'_>,
    layout_map: &LayoutMap,
    resize: &PaneResizeState,
    theme: Theme,
) {
    let buf = frame.buffer_mut();
    let style = Style::new().fg(theme.accent).add_modifier(Modifier::BOLD);
    for handle in layout_map.dividers() {
        if !resize.is_highlighted(handle.id) {
            continue;
        }
        for y in handle.y_start..handle.y_end {
            if let Some(cell) = buf.cell_mut((handle.x, y)) {
                cell.set_symbol("┃").set_style(style);
            }
        }
    }
}

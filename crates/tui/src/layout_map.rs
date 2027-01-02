//! WHAT: Per-frame registry mapping rendered `Rect`s to mouse click and scroll targets.
//! WHY:  Guarantees mouse hit-testing always matches the exact drawn layout across resizes.
//! FLOW: Components register `Rect`s during render -> Mouse events query `LayoutMap`.

use app_domain::vod::SortField;
use ratatui::layout::{Position, Rect};

use crate::pane_resize::{DividerId, ResizeHandle};
use crate::state::{ActiveTab, KindFilter};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitTarget {
    Tab(ActiveTab),
    SpotlightPill,
    UpdatePill,
    AddProvider,
    ProviderRow(usize),
    KindFilter(KindFilter),
    CategoryRow(usize),
    CatalogHeader(SortField),
    CatalogRow(usize),
    SearchBar,
    SortPill,
    BackToCatalog,
    InspectorSeasonsBtn,
    InspectorPlayBtn,
    InspectorDownloadBtn,
    InspectorEmbedSubsBtn,
    InspectorToggle,
    OpenSubtitleSettings,
    OpenHelp,
    ActivityBar,
    ProviderTabAction(ProviderTabButton),
    ProviderTabRow(usize),
    DownloadTabAction(DownloadTabButton),
    DownloadTabRow(usize),
    DownloadCheck(usize),
    ModalConfirm,
    ModalCancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderTabButton {
    Add,
    Edit,
    Test,
    Activate,
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadTabButton {
    Pause,
    Resume,
    Cancel,
    Discard,
    ClearCompleted,
    ClearFailed,
    ToggleAll,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollTarget {
    Sidebar,
    MainList,
    Inspector,
}

#[derive(Debug, Default, Clone)]
pub struct LayoutMap {
    clicks: Vec<(Rect, HitTarget)>,
    scrolls: Vec<(Rect, ScrollTarget)>,
    dividers: Vec<ResizeHandle>,
}

impl LayoutMap {
    pub fn clear(&mut self) {
        self.clicks.clear();
        self.scrolls.clear();
        self.dividers.clear();
    }

    pub fn register_click(&mut self, rect: Rect, target: HitTarget) {
        if rect.width > 0 && rect.height > 0 {
            self.clicks.push((rect, target));
        }
    }

    pub fn register_tab(&mut self, tab: ActiveTab, rect: Rect) {
        self.register_click(rect, HitTarget::Tab(tab));
    }

    pub fn register_spotlight_pill(&mut self, rect: Rect) {
        self.register_click(rect, HitTarget::SpotlightPill);
    }

    pub fn register_kind_filter(&mut self, filter: KindFilter, rect: Rect) {
        self.register_click(rect, HitTarget::KindFilter(filter));
    }

    pub fn register_sidebar_category(&mut self, idx: usize, rect: Rect) {
        self.register_click(rect, HitTarget::CategoryRow(idx));
    }

    pub fn register_scroll_zone(&mut self, target: ScrollTarget, rect: Rect) {
        if rect.width > 0 && rect.height > 0 {
            self.scrolls.push((rect, target));
        }
    }

    pub fn register_divider(&mut self, id: DividerId, x: u16, y_start: u16, y_end: u16) {
        if y_end > y_start {
            self.dividers.push(ResizeHandle {
                id,
                x,
                y_start,
                y_end,
            });
        }
    }

    #[must_use]
    pub fn dividers(&self) -> &[ResizeHandle] {
        &self.dividers
    }

    #[must_use]
    pub fn hit_test_divider(&self, col: u16, row: u16) -> Option<DividerId> {
        self.dividers
            .iter()
            .rev()
            .find(|h| h.contains(col, row))
            .map(|h| h.id)
    }

    /// Last-registered overlapping target wins so floating modals capture clicks over panes.
    #[must_use]
    pub fn hit_test_click(&self, col: u16, row: u16) -> Option<HitTarget> {
        let pos = Position::new(col, row);
        self.clicks
            .iter()
            .rev()
            .find(|(rect, _)| rect.contains(pos))
            .map(|(_, target)| *target)
    }

    #[must_use]
    pub fn hit_test_scroll(&self, col: u16, row: u16) -> Option<ScrollTarget> {
        let pos = Position::new(col, row);
        self.scrolls
            .iter()
            .rev()
            .find(|(rect, _)| rect.contains(pos))
            .map(|(_, target)| *target)
    }
}

//! WHAT: Unit tests for responsive shell breakpoints and mouse `LayoutMap` hit-testing.
//! WHY:  Keeps mouse clicks/scrolls aligned with every rendered panel across resize modes.
//! FLOW: `Rect` + `LayoutMap` registration -> `hit_test_click` / `hit_test_scroll`.

use app_tui::layout::{compute_shell_areas, Breakpoint};
use app_tui::layout_map::{HitTarget, LayoutMap, ScrollTarget};
use app_tui::state::{ActiveTab, FocusPane, KindFilter};
use ratatui::layout::Rect;

#[test]
fn breakpoint_thresholds_match_spec() {
    assert_eq!(Breakpoint::from_width(140), Breakpoint::Wide);
    assert_eq!(Breakpoint::from_width(120), Breakpoint::Wide);
    assert_eq!(Breakpoint::from_width(119), Breakpoint::Medium);
    assert_eq!(Breakpoint::from_width(80), Breakpoint::Medium);
    assert_eq!(Breakpoint::from_width(79), Breakpoint::Compact);
    assert_eq!(Breakpoint::from_width(60), Breakpoint::Compact);
}

#[test]
fn shell_areas_adapt_to_wide_medium_and_compact() {
    let wide = compute_shell_areas(Rect::new(0, 0, 140, 40), true, FocusPane::Main);
    assert!(wide.sidebar.is_some());
    assert!(wide.main.is_some());
    assert!(wide.inspector.is_some());
    assert!(wide.breadcrumb.is_none());

    let wide_closed = compute_shell_areas(Rect::new(0, 0, 140, 40), false, FocusPane::Main);
    assert!(wide_closed.sidebar.is_some());
    assert!(wide_closed.inspector.is_none());

    let medium = compute_shell_areas(Rect::new(0, 0, 100, 32), false, FocusPane::Main);
    assert!(medium.sidebar.is_some());
    assert!(medium.main.is_some());
    assert!(medium.inspector.is_none());

    let compact = compute_shell_areas(Rect::new(0, 0, 70, 26), true, FocusPane::Sidebar);
    assert!(compact.breadcrumb.is_some());
    assert!(compact.sidebar.is_some());
    assert!(compact.main.is_none());
    assert!(compact.inspector.is_none());
}

#[test]
fn layout_map_hit_tests_clicks_and_scroll_zones() {
    let mut map = LayoutMap::default();
    map.register_tab(ActiveTab::Library, Rect::new(40, 0, 10, 1));
    map.register_tab(ActiveTab::Downloads, Rect::new(51, 0, 11, 1));
    map.register_spotlight_pill(Rect::new(125, 0, 12, 1));
    map.register_kind_filter(KindFilter::Series, Rect::new(1, 7, 20, 1));
    map.register_sidebar_category(0, Rect::new(1, 12, 20, 1));
    map.register_scroll_zone(ScrollTarget::MainList, Rect::new(25, 2, 70, 30));

    assert_eq!(
        map.hit_test_click(42, 0),
        Some(HitTarget::Tab(ActiveTab::Library))
    );
    assert_eq!(
        map.hit_test_click(55, 0),
        Some(HitTarget::Tab(ActiveTab::Downloads))
    );
    assert_eq!(map.hit_test_click(130, 0), Some(HitTarget::SpotlightPill));
    assert_eq!(
        map.hit_test_click(5, 7),
        Some(HitTarget::KindFilter(KindFilter::Series))
    );
    assert_eq!(map.hit_test_click(5, 12), Some(HitTarget::CategoryRow(0)));
    assert_eq!(map.hit_test_click(139, 0), None);
    assert_eq!(map.hit_test_scroll(40, 10), Some(ScrollTarget::MainList));
    assert_eq!(map.hit_test_scroll(10, 10), None);

    map.clear();
    assert_eq!(map.hit_test_click(42, 0), None);
    assert_eq!(map.hit_test_scroll(40, 10), None);
}

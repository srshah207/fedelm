//! WHAT: TDD tests for the unified, reusable cross-tab pane resize engine.
//! WHY:  Verifies divider hit-testing, width clamping, drag, double-click reset, hover highlight, and `[`/`]`.
//! FLOW: Synthetic `LayoutMap` / `AppState` -> Mouse & key events -> Width & render assertions.

use app_tui::layout::compute_shell_areas_with_widths;
use app_tui::layout_map::LayoutMap;
use app_tui::pane_resize::{
    DividerId, PaneResizeState, PaneWidths, DEFAULT_INSPECTOR_WIDTH, DEFAULT_SIDEBAR_WIDTH,
    MIN_MAIN_WIDTH, MIN_SIDEBAR_WIDTH,
};
use app_tui::reducer::reduce;
use app_tui::state::{ActiveTab, AppState, FocusPane};
use app_tui::theme::ThemeMode;
use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;
use ratatui::Terminal;

#[test]
fn divider_hit_test_matches_seam_within_one_column() {
    let mut map = LayoutMap::default();
    map.register_divider(DividerId::SidebarMain, 22, 1, 30);
    assert_eq!(map.hit_test_divider(20, 10), None);
    assert_eq!(map.hit_test_divider(21, 10), Some(DividerId::SidebarMain));
    assert_eq!(map.hit_test_divider(22, 10), Some(DividerId::SidebarMain));
    assert_eq!(map.hit_test_divider(23, 10), Some(DividerId::SidebarMain));
    assert_eq!(map.hit_test_divider(24, 10), None);
    assert_eq!(map.hit_test_divider(22, 0), None);
    assert_eq!(map.hit_test_divider(22, 30), None);
}

#[test]
fn pane_widths_clamp_drag_and_preserve_min_main_width() {
    let mut widths = PaneWidths::default();
    widths.apply_drag(DividerId::SidebarMain, 38, 0, 140, true);
    assert_eq!(widths.sidebar, 38);

    // Extreme right drag must keep Main >= MIN_MAIN_WIDTH and cap at MAX_SIDEBAR_WIDTH.
    widths.apply_drag(DividerId::SidebarMain, 120, 0, 140, true);
    let (sb, insp) = widths.resolved_wide(140, true);
    assert!(140 - sb - insp >= MIN_MAIN_WIDTH);

    // Extreme left drag clamps cleanly to MIN_SIDEBAR_WIDTH.
    widths.apply_drag(DividerId::SidebarMain, 2, 0, 140, true);
    assert_eq!(widths.sidebar, MIN_SIDEBAR_WIDTH);

    // Inspector drag grows from the right edge.
    widths.apply_drag(DividerId::MainInspector, 80, 0, 140, true);
    assert_eq!(widths.inspector, 60);

    widths.reset(DividerId::SidebarMain);
    widths.reset(DividerId::MainInspector);
    assert_eq!(widths.sidebar, DEFAULT_SIDEBAR_WIDTH);
    assert_eq!(widths.inspector, DEFAULT_INSPECTOR_WIDTH);
}

#[test]
fn resize_state_tracks_hover_drag_and_double_click_reset() {
    let mut map = LayoutMap::default();
    map.register_divider(DividerId::SidebarMain, 22, 1, 30);
    let area = Rect::new(0, 0, 140, 40);
    let mut resize = PaneResizeState::default();

    assert!(resize.on_mouse_move(&map, 22, 10));
    assert_eq!(resize.hovered, Some(DividerId::SidebarMain));
    assert!(resize.is_highlighted(DividerId::SidebarMain));

    assert!(resize.on_mouse_down(&map, 22, 10, 10));
    assert!(resize.on_mouse_drag(area, true, 34));
    assert_eq!(resize.widths.sidebar, 34);
    assert!(resize.on_mouse_up());
    assert_eq!(resize.dragging, None);

    // Double-click (two clicks without dragging) within threshold resets width to default.
    assert!(resize.on_mouse_down(&map, 22, 10, 12));
    assert!(resize.on_mouse_up());
    assert!(resize.on_mouse_down(&map, 22, 10, 14));
    assert_eq!(resize.widths.sidebar, DEFAULT_SIDEBAR_WIDTH);
}

#[test]
fn drag_works_on_all_tabs_and_brackets_nudge_sidebar() {
    let mut state = AppState::new(ThemeMode::Dark);
    let mut term = Terminal::new(TestBackend::new(140, 40)).unwrap();

    for tab in [
        ActiveTab::Library,
        ActiveTab::Downloads,
        ActiveTab::Providers,
    ] {
        state.active_tab = tab;
        state.pane_resize.widths.reset(DividerId::SidebarMain);
        term.draw(|f| app_tui::components::render(f, &mut state))
            .unwrap();

        let seam = state.pane_resize.widths.sidebar;
        let _ = reduce(
            &mut state,
            Action_mouse(MouseEventKind::Down(MouseButton::Left), seam, 10),
        );
        let _ = reduce(
            &mut state,
            Action_mouse(MouseEventKind::Drag(MouseButton::Left), seam + 10, 10),
        );
        let _ = reduce(
            &mut state,
            Action_mouse(MouseEventKind::Up(MouseButton::Left), seam + 10, 10),
        );
        assert_eq!(state.pane_resize.widths.sidebar, seam + 10);
    }

    // Keyboard `[` / `]` fallback nudges width symmetrically.
    let before = state.pane_resize.widths.sidebar;
    let _ = reduce(&mut state, key_press(KeyCode::Char(']')));
    assert_eq!(state.pane_resize.widths.sidebar, before + 2);
    let _ = reduce(&mut state, key_press(KeyCode::Char('[')));
    assert_eq!(state.pane_resize.widths.sidebar, before);

    // Layout honors the updated sidebar width immediately.
    let areas = compute_shell_areas_with_widths(
        Rect::new(0, 0, 140, 40),
        true,
        FocusPane::Main,
        state.pane_resize.widths,
    );
    assert_eq!(
        areas.sidebar.unwrap().width,
        state.pane_resize.widths.sidebar
    );
}

#[test]
fn hovering_divider_draws_grip_glyph_on_seam() {
    let mut state = AppState::new(ThemeMode::Dark);
    let mut term = Terminal::new(TestBackend::new(140, 40)).unwrap();
    term.draw(|f| app_tui::components::render(f, &mut state))
        .unwrap();

    let _ = reduce(
        &mut state,
        Action_mouse(MouseEventKind::Moved, DEFAULT_SIDEBAR_WIDTH, 10),
    );
    term.draw(|f| app_tui::components::render(f, &mut state))
        .unwrap();
    let sym = term.backend().buffer()[(DEFAULT_SIDEBAR_WIDTH, 10)].symbol();
    assert_eq!(sym, "┃");
}

#[allow(non_snake_case)]
fn Action_mouse(kind: MouseEventKind, column: u16, row: u16) -> app_tui::action::Action {
    app_tui::action::Action::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
}

fn key_press(code: KeyCode) -> app_tui::action::Action {
    app_tui::action::Action::Key(KeyEvent {
        code,
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Press,
        state: KeyEventState::NONE,
    })
}

//! WHAT: TDD tests for scrollable sidebar (providers & categories), mouse wheel, and focus-aware arrows.
//! WHY:  Ensures `Tab` switches focus cleanly and `↑`/`↓` + mouse wheel scroll whichever pane is active.
//! FLOW: Seed overflowing `AppState` -> Render / key / wheel events -> Index & scroll assertions.

use app_domain::provider::ProviderProfile;
use app_domain::value_objects::PortalUrl;
use app_domain::vod::{Category, VodItem, VodKind};
use app_tui::action::{Action, Effect};
use app_tui::reducer::reduce;
use app_tui::state::{ActiveTab, AppState, FocusPane};
use app_tui::theme::ThemeMode;
use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers, MouseEvent, MouseEventKind,
};
use jiff::Timestamp;
use ratatui::backend::TestBackend;
use ratatui::Terminal;
use uuid::Uuid;

fn key(code: KeyCode) -> Action {
    Action::Key(KeyEvent {
        code,
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Press,
        state: KeyEventState::NONE,
    })
}

fn wheel(kind: MouseEventKind, column: u16, row: u16) -> Action {
    Action::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
}

fn make_provider(idx: usize) -> ProviderProfile {
    let now = Timestamp::now();
    ProviderProfile {
        id: Uuid::new_v4(),
        name: format!("Portal-{idx:02}"),
        portal_url: PortalUrl::parse("https://portal.example.test/server/load.php", false)
            .expect("valid test portal URL"),
        allow_insecure_http: false,
        secret_backend: app_domain::provider::SecretBackend::Memory,
        has_portal_auth: false,
        portal_username: None,
        default_language: None,
        default_quality: app_domain::value_objects::QualityHeight::new(1080)
            .expect("valid quality"),
        default_output_dir: None,
        max_connections: 8,
        chunk_size_mb: 4,
        max_concurrent_jobs: 2,
        is_active: idx == 0,
        last_test_status: None,
        last_test_latency_ms: None,
        last_test_message: None,
        last_tested_at: None,
        device_profile: app_domain::device_profile::DeviceProfile::default(),
        identity_summary: app_domain::device_profile::DeviceIdentitySummary::default(),
        created_at: now,
        updated_at: now,
    }
}

fn make_categories(count: usize) -> Vec<Category> {
    (0..count)
        .map(|i| Category {
            id: i.to_string(),
            title: format!("Cat-{i:02}"),
            alias: format!("cat-{i}"),
            censored: false,
        })
        .collect()
}

fn make_vod(idx: usize) -> VodItem {
    VodItem {
        id: idx.to_string(),
        name: format!("Movie-{idx:02}"),
        kind: VodKind::Movie,
        year: Some(2025),
        rating: Some(7.5),
        genres: vec!["Drama".to_owned()],
        director: None,
        actors: vec![],
        description: Some("A long synopsis for inspector scrolling.".to_owned()),
        poster_url: None,
        added_at: Some("2026-12-30".to_owned()),
        cmd: Some(format!("/media/{idx}.mpg")),
        legacy_series_episodes: vec![],
        imdb_id: None,
        tmdb_id: None,
    }
}

fn buf_text(term: &Terminal<TestBackend>) -> String {
    term.backend()
        .buffer()
        .content()
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect()
}

#[test]
fn tab_cycles_focus_and_arrows_drive_categories_movies_and_inspector() {
    let mut state = AppState::new(ThemeMode::Dark);
    state.active_tab = ActiveTab::Library;
    state.library.categories = make_categories(25);
    state.library.items = (0..10).map(make_vod).collect();
    state.focus = FocusPane::Main;

    // Tab: Main -> Inspector
    let _ = reduce(&mut state, key(KeyCode::Tab));
    assert_eq!(state.focus, FocusPane::Inspector);
    let _ = reduce(&mut state, key(KeyCode::Down));
    assert!(state.library.inspector_scroll > 0);
    assert_eq!(state.library.selected_row, 0);

    // Tab: Inspector -> Sidebar
    let _ = reduce(&mut state, key(KeyCode::Tab));
    assert_eq!(state.focus, FocusPane::Sidebar);
    let _ = reduce(&mut state, key(KeyCode::Down));
    let _ = reduce(&mut state, key(KeyCode::Down));
    assert_eq!(state.library.selected_category_idx, 2);
    assert_eq!(state.library.selected_row, 0);

    // Enter loads selected category and moves focus to Main so arrows move movies.
    let effects = reduce(&mut state, key(KeyCode::Enter));
    assert!(effects
        .iter()
        .any(|e| matches!(e, Effect::LoadCatalogPage { append: false, .. })));
    assert_eq!(state.focus, FocusPane::Main);

    let _ = reduce(&mut state, key(KeyCode::Down));
    assert_eq!(state.library.selected_row, 1);
}

#[test]
fn sidebar_scrolls_overflowing_providers_and_categories_into_view() {
    let mut state = AppState::new(ThemeMode::Dark);
    state.providers = (0..15).map(make_provider).collect();
    state.library.categories = make_categories(30);
    state.focus = FocusPane::Sidebar;
    let mut term = Terminal::new(TestBackend::new(140, 22)).unwrap();

    term.draw(|f| app_tui::components::render(f, &mut state))
        .unwrap();
    let top_text = buf_text(&term);
    assert!(top_text.contains("Portal-00"));
    assert!(!top_text.contains("Cat-29"));

    // Wheel down over sidebar reveals later categories and moves past top providers.
    for _ in 0..16 {
        let _ = reduce(&mut state, wheel(MouseEventKind::ScrollDown, 5, 10));
    }
    term.draw(|f| app_tui::components::render(f, &mut state))
        .unwrap();
    let scrolled_text = buf_text(&term);
    assert!(
        scrolled_text.contains("Cat-29"),
        "expected Cat-29 visible after scrolling sidebar down"
    );
    assert!(state.sidebar_scroll > 0);

    // Scroll back up to restore top rows.
    for _ in 0..20 {
        let _ = reduce(&mut state, wheel(MouseEventKind::ScrollUp, 5, 10));
    }
    assert_eq!(state.sidebar_scroll, 0);
}

#[test]
fn mouse_wheel_scrolls_main_list_and_inspector_zones() {
    let mut state = AppState::new(ThemeMode::Dark);
    state.library.items = (0..20).map(make_vod).collect();
    let mut term = Terminal::new(TestBackend::new(140, 32)).unwrap();
    term.draw(|f| app_tui::components::render(f, &mut state))
        .unwrap();

    let _ = reduce(&mut state, wheel(MouseEventKind::ScrollDown, 50, 10));
    assert!(state.library.selected_row > 0);

    let _ = reduce(&mut state, wheel(MouseEventKind::ScrollDown, 120, 24));
    assert!(state.library.inspector_scroll > 0);
}

#[test]
fn inspector_scrolls_wrapped_long_synopsis_and_clamps_offset() {
    let mut state = AppState::new(ThemeMode::Dark);
    let mut item = make_vod(1);
    item.description = Some(format!(
        "{} UNIQUE_END_MARKER",
        "Alliances cross borders and rivalries divide continents as players compete. ".repeat(18)
    ));
    state.library.items = vec![item];
    state.focus = FocusPane::Inspector;

    let mut term = Terminal::new(TestBackend::new(140, 32)).expect("test terminal");
    term.draw(|f| app_tui::components::render(f, &mut state))
        .expect("initial draw");
    assert!(!buf_text(&term).contains("UNIQUE_END_MARKER"));

    for _ in 0..80 {
        let _ = reduce(&mut state, key(KeyCode::Down));
        term.draw(|f| app_tui::components::render(f, &mut state))
            .expect("scroll draw");
    }
    assert!(
        buf_text(&term).contains("UNIQUE_END_MARKER"),
        "scrolling Inspector must reach wrapped end of long synopsis"
    );

    let max_scroll = state.library.inspector_scroll;
    // Overshooting past the bottom must stay clamped so one Up immediately scrolls back.
    let _ = reduce(&mut state, key(KeyCode::Down));
    term.draw(|f| app_tui::components::render(f, &mut state))
        .expect("clamped draw");
    assert_eq!(state.library.inspector_scroll, max_scroll);
}

#[test]
fn catalog_row_click_respects_table_scroll_offset() {
    let mut state = AppState::new(ThemeMode::Dark);
    state.library.items = (0..30).map(make_vod).collect();
    state.library.selected_row = 25;
    let mut term = Terminal::new(TestBackend::new(140, 20)).expect("test terminal");
    term.draw(|f| app_tui::components::render(f, &mut state))
        .expect("draw scrolled catalog");

    let (click_col, click_row, hit_idx) = (0_u16..20)
        .find_map(|row| match state.layout_map.hit_test_click(50, row) {
            Some(app_tui::layout_map::HitTarget::CatalogRow(idx)) => Some((50, row, idx)),
            _ => None,
        })
        .expect("first visible CatalogRow click target");
    assert!(
        hit_idx > 0,
        "first visible CatalogRow after scrolling to row 25 must include table offset, got {hit_idx}"
    );

    let _ = reduce(
        &mut state,
        Action::Mouse(MouseEvent {
            kind: MouseEventKind::Down(crossterm::event::MouseButton::Left),
            column: click_col,
            row: click_row,
            modifiers: KeyModifiers::NONE,
        }),
    );
    assert_eq!(state.library.selected_row, hit_idx);
}

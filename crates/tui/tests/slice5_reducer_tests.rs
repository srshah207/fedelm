//! WHAT: Pure TEA reducer unit tests for Slice 5 catalog, series tree, provider CRUD, and diagnostics.
//! WHY:  Verifies interactive workflows and stale-response guards without live network or terminal IO.
//! FLOW: Seeded `AppState` + Slice 5 `Action`s -> `reduce()` -> Asserted state & `Effect`s.

use app_domain::device_profile::{DeviceIdentitySummary, DeviceProfile};
use app_domain::provider::{
    ConnectionReport, DiagnosticStage, DiagnosticStatus, DiagnosticStepUpdate, ProviderProfile,
    SecretBackend, TestStatus,
};
use app_domain::value_objects::{PortalUrl, QualityHeight};
use app_domain::vod::{
    CatalogPage, Episode, MediaFile, Season, SortDirection, SortField, VodItem, VodKind,
};
use app_tui::action::{Action, Effect};
use app_tui::layout_map::HitTarget;
use app_tui::reducer::reduce;
use app_tui::state::{ActiveTab, AppState, ModalState, ProviderFormState};
use app_tui::theme::ThemeMode;
use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use jiff::Timestamp;
use uuid::Uuid;

fn press(code: KeyCode, modifiers: KeyModifiers) -> Action {
    Action::Key(KeyEvent {
        code,
        modifiers,
        kind: KeyEventKind::Press,
        state: KeyEventState::NONE,
    })
}

fn sample_provider(id: Uuid, name: &str) -> ProviderProfile {
    let ts: Timestamp = "2026-12-28T20:00:00Z".parse().expect("valid ts");
    ProviderProfile {
        id,
        name: name.to_owned(),
        portal_url: PortalUrl::parse("https://portal.example.test/server/load.php", false)
            .expect("valid url"),
        allow_insecure_http: false,
        secret_backend: SecretBackend::Keyring,
        has_portal_auth: false,
        portal_username: None,
        default_language: Some("English".to_owned()),
        default_quality: QualityHeight::new(1080).expect("valid quality"),
        default_output_dir: None,
        max_connections: 8,
        max_concurrent_jobs: 2,
        chunk_size_mb: 4,
        device_profile: DeviceProfile::default(),
        identity_summary: DeviceIdentitySummary::default(),
        is_active: true,
        last_test_status: Some(TestStatus::Ok),
        last_test_latency_ms: Some(40),
        last_test_message: Some("Connected in 40ms".to_owned()),
        last_tested_at: Some(ts),
        created_at: ts,
        updated_at: ts,
    }
}

fn sample_vod(id: &str, name: &str, kind: VodKind) -> VodItem {
    VodItem {
        id: id.to_owned(),
        name: name.to_owned(),
        kind,
        year: Some(2024),
        rating: Some(8.4),
        genres: vec!["Drama".to_owned()],
        director: Some("Jane Director".to_owned()),
        actors: vec!["Actor One".to_owned()],
        description: Some("A compelling sample synopsis.".to_owned()),
        poster_url: None,
        added_at: Some("2026-12-01".to_owned()),
        cmd: None,
        legacy_series_episodes: Vec::new(),
        imdb_id: None,
        tmdb_id: None,
    }
}

#[test]
fn search_updates_request_seq_and_drops_stale_catalog_page() {
    let mut state = AppState::new(ThemeMode::Dark);
    let _ = reduce(&mut state, press(KeyCode::Char('/'), KeyModifiers::NONE));
    assert!(state.library.search_focused);

    for ch in "dune".chars() {
        let _ = reduce(&mut state, press(KeyCode::Char(ch), KeyModifiers::NONE));
    }
    let effects = reduce(&mut state, press(KeyCode::Enter, KeyModifiers::NONE));
    assert!(!state.library.search_focused);
    let new_seq = state.request_seq;
    assert!(effects.iter().any(|e| matches!(
        e,
        Effect::LoadCatalogPage { seq, query, append: false }
        if *seq == new_seq && query.search.as_deref() == Some("dune")
    )));

    // Stale page response must be ignored.
    let stale_page = CatalogPage {
        items: vec![sample_vod("99", "Stale Item", VodKind::Movie)],
        total_items: 1,
        page: 1,
        page_size: 50,
        has_more: false,
    };
    let _ = reduce(
        &mut state,
        Action::CatalogPageLoaded {
            seq: new_seq - 1,
            append: false,
            result: Ok(stale_page),
        },
    );
    assert_eq!(state.library.items, []);
}

#[test]
fn sort_header_click_toggles_direction_and_triggers_reload() {
    let mut state = AppState::new(ThemeMode::Dark);
    state.library.sort.field = SortField::Rating;
    state.library.sort.direction = SortDirection::Desc;
    state.layout_map.register_click(
        ratatui::layout::Rect::new(10, 4, 10, 1),
        HitTarget::CatalogHeader(SortField::Rating),
    );
    let effects = reduce(
        &mut state,
        Action::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 12,
            row: 4,
            modifiers: KeyModifiers::NONE,
        }),
    );
    assert_eq!(state.library.sort.direction, SortDirection::Asc);
    assert!(effects
        .iter()
        .any(|e| matches!(e, Effect::LoadCatalogPage { append: false, .. })));
}

#[test]
fn scrolling_near_bottom_triggers_lazy_next_page_append() {
    let mut state = AppState::new(ThemeMode::Dark);
    state.library.items = (0..10)
        .map(|i| sample_vod(&i.to_string(), &format!("Title {i}"), VodKind::Movie))
        .collect();
    state.library.total_items = 50;
    state.library.current_page = 1;
    state.library.has_more = true;
    state.library.selected_row = 4;

    let effects = reduce(&mut state, press(KeyCode::Down, KeyModifiers::NONE));
    assert_eq!(state.library.selected_row, 5);
    assert!(effects.iter().any(|e| matches!(
        e,
        Effect::LoadCatalogPage { query, append: true, .. } if query.page == 2
    )));
}

#[test]
fn series_drilldown_loads_hierarchy_and_supports_multiselect() {
    let mut state = AppState::new(ThemeMode::Dark);
    let series = sample_vod("s1", "Dark Matter", VodKind::Series);
    state.library.items = vec![series.clone()];

    let effects = reduce(&mut state, press(KeyCode::Enter, KeyModifiers::NONE));
    assert!(state.library.drill_down.is_some());
    assert!(effects
        .iter()
        .any(|e| matches!(e, Effect::LoadSeasons { .. })));

    let season = Season {
        id: "se1".to_owned(),
        video_id: "s1".to_owned(),
        name: "Season 1".to_owned(),
        number: 1,
    };
    let seq = state.request_seq;
    let _ = reduce(
        &mut state,
        Action::SeasonsLoaded {
            seq,
            vod_id: "s1".to_owned(),
            result: Ok(vec![season.clone()]),
        },
    );

    // Expanding season emits LoadEpisodes.
    let effects = reduce(&mut state, press(KeyCode::Right, KeyModifiers::NONE));
    assert!(effects
        .iter()
        .any(|e| matches!(e, Effect::LoadEpisodes { .. })));

    let ep_seq = state.request_seq;
    let _ = reduce(
        &mut state,
        Action::EpisodesLoaded {
            seq: ep_seq,
            season_id: "se1".to_owned(),
            result: Ok(vec![
                Episode {
                    id: "e1".to_owned(),
                    video_id: "s1".to_owned(),
                    season_id: "se1".to_owned(),
                    number: 1,
                    name: "Pilot".to_owned(),
                    cmd: "/cmd/1".to_owned(),
                    protocol: "custom".to_owned(),
                },
                Episode {
                    id: "e2".to_owned(),
                    video_id: "s1".to_owned(),
                    season_id: "se1".to_owned(),
                    number: 2,
                    name: "Second".to_owned(),
                    cmd: "/cmd/2".to_owned(),
                    protocol: "custom".to_owned(),
                },
            ]),
        },
    );

    // Select all episodes in season via `a`.
    let _ = reduce(&mut state, press(KeyCode::Char('a'), KeyModifiers::NONE));
    let drill = state
        .library
        .drill_down
        .as_ref()
        .expect("drill down active");
    assert_eq!(drill.selected_episode_ids.len(), 2);

    let file_seq = state.request_seq;
    // Loading files stores renditions cleanly.
    let _ = reduce(
        &mut state,
        Action::FilesLoaded {
            seq: file_seq,
            episode_id: "e1".to_owned(),
            result: Ok(vec![MediaFile {
                id: "f1".to_owned(),
                video_id: "s1".to_owned(),
                series_id: "e1".to_owned(),
                name: "1080p.mkv".to_owned(),
                cmd: "/file/1".to_owned(),
                protocol: "custom".to_owned(),
                quality: Some(QualityHeight::new(1080).expect("valid height")),
            }]),
        },
    );

    // Esc returns to catalog table.
    let _ = reduce(&mut state, press(KeyCode::Esc, KeyModifiers::NONE));
    assert!(state.library.drill_down.is_none());
}

#[test]
fn provider_form_validates_live_toggles_mask_and_allows_edit_without_mac() {
    let mut create_form = ProviderFormState::new_empty();
    let errs = create_form.validate();
    assert_ne!(errs, Vec::<String>::new());
    assert!(create_form.mac_masked);

    create_form.toggle_mac_reveal();
    assert!(!create_form.mac_masked);

    let profile = sample_provider(Uuid::nil(), "Home Portal");
    let mut edit_form = ProviderFormState::for_edit(&profile);
    edit_form.name_input.delete_line_by_head();
    edit_form.name_input.insert_str("Renamed Portal");
    // Empty MAC on edit must remain valid so metadata edits never force secret re-entry.
    assert_eq!(edit_form.validate(), Vec::<String>::new());
}

#[test]
fn test_connection_modal_tracks_live_stages_and_cancels_on_esc() {
    let mut state = AppState::new(ThemeMode::Dark);
    let provider = sample_provider(Uuid::nil(), "Living Room");
    state.active_provider_id = Some(provider.id);
    state.providers = vec![provider];
    state.active_tab = ActiveTab::Providers;

    let effects = reduce(&mut state, press(KeyCode::Char('t'), KeyModifiers::NONE));
    assert!(matches!(state.modal, Some(ModalState::TestConnection(_))));
    assert!(effects
        .iter()
        .any(|e| matches!(e, Effect::StartTestConnection { .. })));

    let _ = reduce(
        &mut state,
        Action::TestConnStep(DiagnosticStepUpdate {
            stage: DiagnosticStage::EndpointValidation,
            status: DiagnosticStatus::Passed,
            latency_ms: Some(2),
            detail: Some("URL & MAC policy valid".to_owned()),
        }),
    );
    let _ = reduce(
        &mut state,
        Action::TestConnFinished(Ok(ConnectionReport {
            overall_status: TestStatus::Ok,
            total_latency_ms: 48,
            summary: "Connected in 48ms".to_owned(),
            steps: Vec::new(),
        })),
    );
    if let Some(ModalState::TestConnection(modal)) = &state.modal {
        assert!(modal.finished);
        assert_eq!(modal.overall_status, Some(TestStatus::Ok));
    } else {
        panic!("expected test connection modal");
    }

    let effects = reduce(&mut state, press(KeyCode::Esc, KeyModifiers::NONE));
    assert!(state.modal.is_none());
    assert!(effects.contains(&Effect::CancelTestConnection));
}

#[test]
fn provider_delete_requires_confirmation_sheet() {
    let mut state = AppState::new(ThemeMode::Dark);
    let id = Uuid::nil();
    state.providers = vec![sample_provider(id, "To Delete")];
    state.active_tab = ActiveTab::Providers;

    let effects = reduce(&mut state, press(KeyCode::Char('x'), KeyModifiers::NONE));
    assert_eq!(effects, []);
    assert!(matches!(
        state.modal,
        Some(ModalState::ConfirmDeleteProvider { .. })
    ));

    let effects = reduce(&mut state, press(KeyCode::Char('y'), KeyModifiers::NONE));
    assert!(state.modal.is_none());
    assert!(effects.contains(&Effect::DeleteProvider(id)));
}

#[test]
fn series_and_catalog_errors_clear_loading_and_show_toast() {
    use app_domain::error::DomainError;
    use app_tui::state::ToastLevel;

    let mut state = AppState::new(ThemeMode::Dark);
    let vod = sample_vod("24344", "Anupama", VodKind::Series);
    state.library.items = vec![vod.clone()];
    let effects = reduce(&mut state, press(KeyCode::Enter, KeyModifiers::NONE));
    let seq = match &effects[0] {
        Effect::LoadSeasons { seq, .. } => *seq,
        other => panic!("expected LoadSeasons, got {other:?}"),
    };
    assert!(state.library.drill_down.as_ref().unwrap().is_loading);

    let _ = reduce(
        &mut state,
        Action::SeasonsLoaded {
            seq,
            vod_id: vod.id.clone(),
            result: Err(DomainError::IncompleteCatalog(
                "exceeded pagination safety cap".to_owned(),
            )),
        },
    );
    let drill = state.library.drill_down.as_ref().unwrap();
    assert!(
        !drill.is_loading,
        "SeasonsLoaded(Err) must clear is_loading"
    );
    assert!(
        drill
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("pagination safety cap")),
        "expected last_error set"
    );
    assert!(state
        .toasts
        .iter()
        .any(|t| t.level == ToastLevel::Danger && t.message.contains("pagination safety cap")));

    let ep_seq = state.next_seq();
    state.library.drill_down.as_mut().unwrap().is_loading = true;
    let _ = reduce(
        &mut state,
        Action::EpisodesLoaded {
            seq: ep_seq,
            season_id: "s1".to_owned(),
            result: Err(DomainError::DuplicateEpisode(1)),
        },
    );
    assert!(
        !state.library.drill_down.as_ref().unwrap().is_loading,
        "EpisodesLoaded(Err) must clear is_loading"
    );

    let cat_seq = state.next_seq();
    state.library.is_loading = true;
    let _ = reduce(
        &mut state,
        Action::CatalogPageLoaded {
            seq: cat_seq,
            append: false,
            result: Err(DomainError::Network("timeout".to_owned())),
        },
    );
    assert!(!state.library.is_loading);
}

#[test]
fn series_tree_renders_error_and_empty_states_without_stuck_loading_text() {
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    let mut state = AppState::new(ThemeMode::Dark);
    let vod = sample_vod("24344", "Anupama", VodKind::Series);
    state.library.drill_down = Some(app_tui::state::SeriesDrillDown::new(vod));
    let mut term = Terminal::new(TestBackend::new(100, 24)).unwrap();

    term.draw(|f| app_tui::components::render(f, &mut state))
        .unwrap();
    let empty_text: String = term
        .backend()
        .buffer()
        .content()
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect();
    assert!(!empty_text.contains("Loading seasons..."));
    assert!(empty_text.contains("No seasons found"));

    state.library.drill_down.as_mut().unwrap().last_error =
        Some("exceeded pagination safety cap".to_owned());
    term.draw(|f| app_tui::components::render(f, &mut state))
        .unwrap();
    let err_text: String = term
        .backend()
        .buffer()
        .content()
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect();
    assert!(err_text.contains("exceeded pagination safety cap"));
}

#[test]
fn clicking_sidebar_category_exits_drilldown_clears_search_and_moves_arrows() {
    use app_domain::vod::Category;
    use app_tui::state::FocusPane;
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

    let mut state = AppState::new(ThemeMode::Dark);
    state.library.categories = vec![
        Category {
            id: "*".to_owned(),
            title: "All".to_owned(),
            alias: "all".to_owned(),
            censored: false,
        },
        Category {
            id: "10".to_owned(),
            title: "Movies".to_owned(),
            alias: "movies".to_owned(),
            censored: false,
        },
    ];
    state.library.items = vec![
        sample_vod("1", "Movie A", VodKind::Movie),
        sample_vod("2", "Movie B", VodKind::Movie),
    ];
    state.library.drill_down = Some(app_tui::state::SeriesDrillDown::new(sample_vod(
        "9",
        "Open Series",
        VodKind::Series,
    )));
    state.library.search_focused = true;
    state.focus = FocusPane::Sidebar;
    state
        .layout_map
        .register_sidebar_category(1, ratatui::layout::Rect::new(2, 10, 18, 1));

    let _ = reduce(
        &mut state,
        Action::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 5,
            row: 10,
            modifiers: KeyModifiers::NONE,
        }),
    );

    assert!(
        state.library.drill_down.is_none(),
        "clicking a sidebar category must exit Series Outline"
    );
    assert!(
        !state.library.search_focused,
        "clicking a sidebar category must release search box focus"
    );
    assert_eq!(state.focus, FocusPane::Main);

    let _ = reduce(
        &mut state,
        Action::Key(KeyEvent {
            code: KeyCode::Down,
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }),
    );
    assert_eq!(state.library.selected_row, 1);
}

#[test]
fn provider_form_edits_max_concurrent_jobs_within_bounds_and_defaults_safe() {
    use app_tui::provider_form::{ProviderFormField, ProviderFormTab};

    let mut form = ProviderFormState::new_empty();
    assert_eq!(form.max_concurrent_jobs, 1);
    assert_eq!(form.max_connections, 4);
    form.name_input.insert_str("Portal");
    form.url_input
        .insert_str("https://portal.example.test/server/load.php");
    form.mac_input.insert_str("00:1A:79:00:00:01");
    form.set_tab(ProviderFormTab::AuthAndDefaults);
    form.focused_field = ProviderFormField::MaxConcurrentJobs;

    let mut state = AppState::new(ThemeMode::Dark);
    state.modal = Some(ModalState::ProviderForm(Box::new(form)));

    // Left at 1 stays clamped at 1; Right steps up and clamps at 4.
    let _ = reduce(&mut state, press(KeyCode::Left, KeyModifiers::NONE));
    for _ in 0..6 {
        let _ = reduce(&mut state, press(KeyCode::Right, KeyModifiers::NONE));
    }
    let ModalState::ProviderForm(f) = state.modal.as_ref().expect("form open") else {
        panic!("expected ProviderForm modal");
    };
    assert_eq!(f.max_concurrent_jobs, 4);
    let draft = f.to_draft().expect("valid draft");
    assert_eq!(draft.max_concurrent_jobs, 4);
    let patch = f.to_patch().expect("valid patch");
    assert_eq!(patch.max_concurrent_jobs, Some(4));

    // Navigating down on AuthAndDefaults scrolls the modal when fields exceed viewport height.
    for _ in 0..2 {
        let _ = reduce(&mut state, press(KeyCode::Tab, KeyModifiers::NONE));
    }
    let ModalState::ProviderForm(f2) = state.modal.as_ref().expect("form open") else {
        panic!("expected ProviderForm modal");
    };
    assert!(f2.device_scroll > 0);
}

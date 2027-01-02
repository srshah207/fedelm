//! WHAT: `TestBackend` + `insta` visual snapshots for all Slice 5 views and modal sheets.
//! WHY:  Locks catalog table, series tree, inspector, provider CRUD, and 5-stage diagnostic visuals.
//! FLOW: Seeded `AppState` -> `render()` onto `TestBackend` -> `insta::assert_snapshot!`.

use app_domain::device_profile::{DeviceIdentitySummary, DeviceProfile};
use app_domain::download::{DownloadJobRecord, DownloadStatus};
use app_domain::provider::{
    DiagnosticStage, DiagnosticStatus, DiagnosticStepUpdate, ProviderProfile, SecretBackend,
    TestStatus,
};
use app_domain::value_objects::{PortalUrl, QualityHeight};
use app_domain::vod::{Category, Episode, Season, VodItem, VodKind};
use app_tui::action::Action;
use app_tui::reducer::reduce;
use app_tui::render;
use app_tui::state::{
    ActiveTab, AppState, ModalState, ProviderFormState, SeriesDrillDown, TestConnectionModalState,
};
use app_tui::theme::ThemeMode;
use jiff::Timestamp;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::Terminal;
use uuid::Uuid;

fn base_state() -> AppState {
    let mut state = AppState::new(ThemeMode::Dark);
    let ts: Timestamp = "2026-12-28T20:00:00Z".parse().expect("valid ts");
    let p1 = ProviderProfile {
        id: Uuid::nil(),
        name: "Living Room".to_owned(),
        portal_url: PortalUrl::parse("https://portal.example.test/server/load.php", false)
            .expect("valid url"),
        allow_insecure_http: false,
        secret_backend: SecretBackend::Keyring,
        has_portal_auth: false,
        portal_username: None,
        default_language: Some("English".to_owned()),
        default_quality: QualityHeight::new(1080).expect("valid height"),
        default_output_dir: None,
        max_connections: 8,
        max_concurrent_jobs: 2,
        chunk_size_mb: 4,
        device_profile: DeviceProfile::default(),
        identity_summary: DeviceIdentitySummary::default(),
        is_active: true,
        last_test_status: Some(TestStatus::Ok),
        last_test_latency_ms: Some(42),
        last_test_message: Some("Connected in 42ms".to_owned()),
        last_tested_at: Some(ts),
        created_at: ts,
        updated_at: ts,
    };
    state.active_provider_id = Some(p1.id);
    state.providers = vec![p1];
    state.library.categories = vec![
        Category {
            id: "*".to_owned(),
            title: "All Categories".to_owned(),
            alias: "all".to_owned(),
            censored: false,
        },
        Category {
            id: "10".to_owned(),
            title: "Web Series".to_owned(),
            alias: "series".to_owned(),
            censored: false,
        },
    ];
    state.library.items = vec![
        VodItem {
            id: "v1".to_owned(),
            name: "Shaque: Trust No One".to_owned(),
            kind: VodKind::Series,
            year: Some(2024),
            rating: Some(8.2),
            genres: vec!["Thriller".to_owned(), "Drama".to_owned()],
            director: Some("Ananya Mehta".to_owned()),
            actors: vec!["Rhea Sen".to_owned(), "Kabir Roy".to_owned()],
            description: Some(
                "An investigative journalist uncovers a web of forged broadcasts across the city."
                    .to_owned(),
            ),
            poster_url: None,
            added_at: Some("2026-12-20".to_owned()),
            cmd: None,
            legacy_series_episodes: Vec::new(),
            imdb_id: None,
            tmdb_id: None,
        },
        VodItem {
            id: "v2".to_owned(),
            name: "Dune: Part Two".to_owned(),
            kind: VodKind::Movie,
            year: Some(2024),
            rating: Some(8.6),
            genres: vec!["Sci-Fi".to_owned()],
            director: Some("Denis Villeneuve".to_owned()),
            actors: Vec::new(),
            description: None,
            poster_url: None,
            added_at: Some("2026-12-18".to_owned()),
            cmd: None,
            legacy_series_episodes: Vec::new(),
            imdb_id: None,
            tmdb_id: None,
        },
    ];
    state.library.total_items = 1420;
    state.downloads.jobs.push(completed_job(ts));
    state
}

fn completed_job(ts: Timestamp) -> DownloadJobRecord {
    let real_path = std::env::temp_dir().join("fedelm-snapshot-shaque.mp4");
    let _ = std::fs::write(&real_path, b"snap");
    DownloadJobRecord {
        id: Uuid::nil(),
        provider_id: Uuid::nil(),
        vod_id: "v1".to_owned(),
        title: "Shaque: Trust No One".to_owned(),
        season_number: Some(1),
        episode_number: Some(1),
        language: Some("Hindi".to_owned()),
        quality: QualityHeight::new(1080).expect("valid height"),
        container: app_domain::subtitle::OutputContainer::Mp4,
        output_path: real_path,
        duration_secs: Some(2400.0),
        status: DownloadStatus::Completed,
        error_message: None,
        subtitle_summary: Some("eng (mov_text)".to_owned()),
        subtitle_warning: None,
        resume_spec: None,
        downloaded_bytes: 0,
        total_bytes: None,
        resumable: true,
        part_dir_name: None,
        paused_at: None,
        created_at: ts,
        updated_at: ts,
    }
}

fn render_to_string(state: &mut AppState, width: u16, height: u16) -> String {
    let _ = reduce(state, Action::Resize(width, height));
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    terminal
        .draw(|frame| render(frame, state))
        .expect("draw succeeds");
    buffer_to_text(terminal.backend().buffer())
}

fn buffer_to_text(buf: &Buffer) -> String {
    let area = buf.area();
    let mut out = String::new();
    for y in 0..area.height {
        for x in 0..area.width {
            out.push_str(buf[(x, y)].symbol());
        }
        if y + 1 < area.height {
            out.push('\n');
        }
    }
    out
}

#[test]
fn library_populated_with_formatted_inspector() {
    let mut state = base_state();
    let rendered = render_to_string(&mut state, 140, 40);
    insta::assert_snapshot!("library_populated_with_formatted_inspector", rendered);
}

#[test]
fn series_drilldown_tree_multi_select() {
    let mut state = base_state();
    let vod = state.library.items[0].clone();
    let mut drill = SeriesDrillDown::new(vod);
    drill.seasons = vec![Season {
        id: "se1".to_owned(),
        video_id: "v1".to_owned(),
        name: "Season 1".to_owned(),
        number: 1,
    }];
    drill.episodes_by_season.insert(
        "se1".to_owned(),
        vec![
            Episode {
                id: "e1".to_owned(),
                video_id: "v1".to_owned(),
                season_id: "se1".to_owned(),
                number: 1,
                name: "Signal Lost".to_owned(),
                cmd: "/cmd/1".to_owned(),
                protocol: "custom".to_owned(),
            },
            Episode {
                id: "e2".to_owned(),
                video_id: "v1".to_owned(),
                season_id: "se1".to_owned(),
                number: 2,
                name: "Static".to_owned(),
                cmd: "/cmd/2".to_owned(),
                protocol: "custom".to_owned(),
            },
        ],
    );
    drill.selected_episode_ids.insert("e1".to_owned());
    drill.tree_state.open(vec!["s:se1".to_owned()]);
    drill
        .tree_state
        .select(vec!["s:se1".to_owned(), "e:e1".to_owned()]);
    state.library.drill_down = Some(drill);
    let rendered = render_to_string(&mut state, 140, 40);
    insta::assert_snapshot!("series_drilldown_tree_multi_select", rendered);
}

#[test]
fn providers_tab_list_view() {
    let mut state = base_state();
    state.active_tab = ActiveTab::Providers;
    let rendered = render_to_string(&mut state, 140, 40);
    insta::assert_snapshot!("providers_tab_list_view", rendered);
}

#[test]
fn provider_form_modal_masked_mac_and_validation() {
    let mut state = base_state();
    state.active_tab = ActiveTab::Providers;
    let mut form = ProviderFormState::new_empty();
    form.name_input.insert_str("Backup Portal");
    form.url_input.insert_str("http://portal.example.test/c/");
    form.mac_input.insert_str("00:1A:79:00:00:01");
    form.validation_errors = form.validate();
    state.modal = Some(ModalState::ProviderForm(Box::new(form)));
    let rendered = render_to_string(&mut state, 140, 40);
    insta::assert_snapshot!("provider_form_modal_masked_mac_and_validation", rendered);
}

#[test]
fn test_connection_modal_running_and_completed() {
    let mut state = base_state();
    let mut modal = TestConnectionModalState::new("Living Room");
    modal.apply_step(DiagnosticStepUpdate {
        stage: DiagnosticStage::EndpointValidation,
        status: DiagnosticStatus::Passed,
        latency_ms: Some(1),
        detail: Some("URL & MAC policy valid".to_owned()),
    });
    modal.apply_step(DiagnosticStepUpdate {
        stage: DiagnosticStage::NetworkReachability,
        status: DiagnosticStatus::Passed,
        latency_ms: Some(18),
        detail: Some("Portal reachable without redirects".to_owned()),
    });
    modal.apply_step(DiagnosticStepUpdate {
        stage: DiagnosticStage::StbHandshake,
        status: DiagnosticStatus::Running,
        latency_ms: None,
        detail: None,
    });
    state.modal = Some(ModalState::TestConnection(Box::new(modal)));
    let rendered = render_to_string(&mut state, 140, 40);
    insta::assert_snapshot!("test_connection_modal_running_and_completed", rendered);
}

#[test]
fn test_connection_modal_failed_with_remediation_hint() {
    let mut state = base_state();
    let mut modal = TestConnectionModalState::new("Bad Endpoint");
    modal.apply_step(DiagnosticStepUpdate {
        stage: DiagnosticStage::EndpointValidation,
        status: DiagnosticStatus::Passed,
        latency_ms: Some(1),
        detail: Some("URL & MAC policy valid".to_owned()),
    });
    modal.apply_step(DiagnosticStepUpdate {
        stage: DiagnosticStage::NetworkReachability,
        status: DiagnosticStatus::Failed,
        latency_ms: Some(25),
        detail: Some(
            "portal redirected (HTTP 302); verify URL ends with /server/load.php, not /c/"
                .to_owned(),
        ),
    });
    modal.apply_step(DiagnosticStepUpdate {
        stage: DiagnosticStage::StbHandshake,
        status: DiagnosticStatus::Skipped,
        latency_ms: None,
        detail: None,
    });
    modal.finished = true;
    modal.overall_status = Some(TestStatus::Failed);
    modal.summary = Some("Network Reachability failed".to_owned());
    state.modal = Some(ModalState::TestConnection(Box::new(modal)));
    let rendered = render_to_string(&mut state, 140, 40);
    insta::assert_snapshot!(
        "test_connection_modal_failed_with_remediation_hint",
        rendered
    );
}

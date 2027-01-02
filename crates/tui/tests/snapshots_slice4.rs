//! WHAT: `TestBackend` + `insta` visual regression snapshots for the Slice 4 Apple-native shell.
//! WHY:  Locks responsive layout geometry, borders, theme rendering, and Spotlight modal appearance.
//! FLOW: Seeded `AppState` -> `render()` onto `TestBackend` -> buffer text -> `insta::assert_snapshot!`.

use app_domain::device_profile::{DeviceIdentitySummary, DeviceProfile};
use app_domain::provider::{ProviderProfile, SecretBackend, TestStatus};
use app_domain::value_objects::{PortalUrl, QualityHeight};
use app_domain::vod::Category;
use app_tui::action::Action;
use app_tui::reducer::reduce;
use app_tui::render;
use app_tui::state::{AppState, ToastLevel};
use app_tui::theme::ThemeMode;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
use jiff::Timestamp;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::Terminal;
use uuid::Uuid;

fn seeded_state(mode: ThemeMode) -> AppState {
    let mut state = AppState::new(mode);
    let ts: Timestamp = "2026-12-28T20:00:00Z".parse().expect("valid timestamp");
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
        Category {
            id: "20".to_owned(),
            title: "4K Movies".to_owned(),
            alias: "movies".to_owned(),
            censored: false,
        },
    ];
    state
}

fn render_to_string(state: &mut AppState, width: u16, height: u16) -> String {
    let _ = reduce(state, Action::Resize(width, height));
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|frame| render(frame, state)).unwrap();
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
fn wide_140x40_apple_dark() {
    let mut state = seeded_state(ThemeMode::Dark);
    let rendered = render_to_string(&mut state, 140, 40);
    insta::assert_snapshot!("wide_140x40_apple_dark", rendered);
}

#[test]
fn medium_100x32_apple_dark() {
    let mut state = seeded_state(ThemeMode::Dark);
    let rendered = render_to_string(&mut state, 100, 32);
    insta::assert_snapshot!("medium_100x32_apple_dark", rendered);
}

#[test]
fn compact_70x26_apple_dark() {
    let mut state = seeded_state(ThemeMode::Dark);
    let rendered = render_to_string(&mut state, 70, 26);
    insta::assert_snapshot!("compact_70x26_apple_dark", rendered);
}

#[test]
fn wide_140x40_apple_light() {
    let mut state = seeded_state(ThemeMode::Light);
    state.push_toast(ToastLevel::Success, "Switched to Studio Light theme");
    let rendered = render_to_string(&mut state, 140, 40);
    insta::assert_snapshot!("wide_140x40_apple_light", rendered);
}

#[test]
fn toasts_render_in_bottom_center_away_from_inspector_poster() {
    let mut state = seeded_state(ThemeMode::Dark);
    state.push_toast(ToastLevel::Success, "Streaming live in VLC (+HLS subs)");
    let rendered = render_to_string(&mut state, 140, 40);
    let lines: Vec<&str> = rendered.lines().collect();
    let toast_row = lines
        .iter()
        .position(|line| line.contains("Streaming live in VLC"))
        .expect("toast message should render completely without truncation");
    assert!(
        toast_row >= 28,
        "toast must render below the Inspector poster area (got row {toast_row})"
    );
    assert!(
        !lines[..12]
            .iter()
            .any(|line| line.contains("Streaming live")),
        "toast must not overlap the top-right poster area"
    );
}

#[test]
fn spotlight_modal_fuzzy_filtered() {
    let mut state = seeded_state(ThemeMode::Dark);
    let _ = reduce(
        &mut state,
        Action::Key(KeyEvent {
            code: KeyCode::Char('k'),
            modifiers: KeyModifiers::CONTROL,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }),
    );
    for ch in "theme".chars() {
        let _ = reduce(
            &mut state,
            Action::Key(KeyEvent {
                code: KeyCode::Char(ch),
                modifiers: KeyModifiers::NONE,
                kind: KeyEventKind::Press,
                state: KeyEventState::NONE,
            }),
        );
    }
    let rendered = render_to_string(&mut state, 140, 40);
    insta::assert_snapshot!("spotlight_modal_fuzzy_filtered", rendered);
}

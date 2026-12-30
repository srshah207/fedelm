//! WHAT: `TestBackend` + `insta` snapshots for the 3-tab macOS Preferences `ProviderFormModal`.
//! WHY:  Locks Basic, Device Identity (with saved secret flags), and Auth & Defaults tabs visually.
//! FLOW: `ProviderFormState` per tab -> `render()` -> `insta::assert_snapshot!`.

use app_domain::device_profile::{DeviceIdentitySummary, DevicePreset, DeviceProfile};
use app_domain::provider::{ProviderProfile, SecretBackend, TestStatus};
use app_domain::value_objects::{PortalUrl, QualityHeight};
use app_tui::action::Action;
use app_tui::reducer::reduce;
use app_tui::render;
use app_tui::state::{ActiveTab, AppState, ModalState, ProviderFormState, ProviderFormTab};
use app_tui::theme::ThemeMode;
use jiff::Timestamp;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::Terminal;
use uuid::Uuid;

fn seeded_state() -> (AppState, ProviderProfile) {
    let mut state = AppState::new(ThemeMode::Dark);
    let ts: Timestamp = "2026-12-28T20:00:00Z".parse().expect("valid ts");
    let p1 = ProviderProfile {
        id: Uuid::nil(),
        name: "Living Room".to_owned(),
        portal_url: PortalUrl::parse("https://portal.example.test/server/load.php", false)
            .expect("valid url"),
        allow_insecure_http: false,
        secret_backend: SecretBackend::Keyring,
        has_portal_auth: true,
        portal_username: Some("demo_user".to_owned()),
        default_language: Some("English".to_owned()),
        default_quality: QualityHeight::new(1080).expect("valid height"),
        default_output_dir: None,
        max_connections: 8,
        max_concurrent_jobs: 2,
        chunk_size_mb: 4,
        device_profile: DeviceProfile::from_preset(DevicePreset::Mag254),
        identity_summary: DeviceIdentitySummary {
            has_serial_number: true,
            has_device_id: true,
            has_device_id2: false,
            has_signature: true,
        },
        is_active: true,
        last_test_status: Some(TestStatus::Ok),
        last_test_latency_ms: Some(42),
        last_test_message: Some("Connected in 42ms".to_owned()),
        last_tested_at: Some(ts),
        created_at: ts,
        updated_at: ts,
    };
    state.active_provider_id = Some(p1.id);
    state.providers = vec![p1.clone()];
    state.active_tab = ActiveTab::Providers;
    (state, p1)
}

fn render_to_string(state: &mut AppState) -> String {
    let _ = reduce(state, Action::Resize(140, 40));
    let backend = TestBackend::new(140, 40);
    let mut terminal = Terminal::new(backend).expect("terminal");
    terminal.draw(|frame| render(frame, state)).expect("draw");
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
fn provider_form_modal_tab1_basic() {
    let (mut state, _) = seeded_state();
    let form = ProviderFormState::new_empty();
    state.modal = Some(ModalState::ProviderForm(Box::new(form)));
    insta::assert_snapshot!(
        "provider_form_modal_tab1_basic",
        render_to_string(&mut state)
    );
}

#[test]
fn provider_form_modal_tab2_device_identity_edit_saved() {
    let (mut state, profile) = seeded_state();
    let mut form = ProviderFormState::for_edit(&profile);
    form.active_tab = ProviderFormTab::DeviceIdentity;
    form.clear_signature = true;
    state.modal = Some(ModalState::ProviderForm(Box::new(form)));
    insta::assert_snapshot!(
        "provider_form_modal_tab2_device_identity_edit_saved",
        render_to_string(&mut state)
    );
}

#[test]
fn provider_form_modal_tab3_auth_and_defaults() {
    let (mut state, profile) = seeded_state();
    let mut form = ProviderFormState::for_edit(&profile);
    form.active_tab = ProviderFormTab::AuthAndDefaults;
    state.modal = Some(ModalState::ProviderForm(Box::new(form)));
    insta::assert_snapshot!(
        "provider_form_modal_tab3_auth_and_defaults",
        render_to_string(&mut state)
    );
}

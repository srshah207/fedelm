//! WHAT: TDD tests and `insta` snapshots for Slice 8A Sparkline, skeletons, and welcome card.
//! WHY:  Verifies 60-sample bandwidth history, peak tracking, cleanup, loading UX, and onboarding.
//! FLOW: `AppState` / `reduce()` / `render()` -> Assertions & deterministic `TestBackend` snapshots.

use std::path::PathBuf;

use app_domain::chunk_planner::ChunkVisualState;
use app_domain::device_profile::{DeviceIdentitySummary, DeviceProfile};
use app_domain::download::{DownloadEvent, DownloadJobRecord, DownloadProgress, DownloadStatus};
use app_domain::provider::{ProviderProfile, SecretBackend, TestStatus};
use app_domain::value_objects::{PortalUrl, QualityHeight};
use app_tui::action::Action;
use app_tui::reducer::reduce;
use app_tui::render;
use app_tui::state::{ActiveTab, AppState, ModalState};
use app_tui::theme::ThemeMode;
use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use jiff::Timestamp;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::Terminal;
use uuid::Uuid;

fn demo_provider() -> ProviderProfile {
    let ts: Timestamp = "2026-12-29T16:00:00Z".parse().expect("valid ts");
    ProviderProfile {
        id: Uuid::from_u128(10),
        name: "Living Room".to_owned(),
        portal_url: PortalUrl::parse("https://portal.example.test/server/load.php", false)
            .expect("valid url"),
        allow_insecure_http: false,
        secret_backend: SecretBackend::Memory,
        has_portal_auth: false,
        portal_username: None,
        default_language: Some("English".to_owned()),
        default_quality: QualityHeight::new(1080).expect("1080"),
        default_output_dir: Some(PathBuf::from("D:/Downloads")),
        max_connections: 8,
        max_concurrent_jobs: 2,
        chunk_size_mb: 4,
        device_profile: DeviceProfile::default(),
        identity_summary: DeviceIdentitySummary::default(),
        is_active: true,
        last_test_status: Some(TestStatus::Ok),
        last_test_latency_ms: Some(38),
        last_test_message: None,
        last_tested_at: Some(ts),
        created_at: ts,
        updated_at: ts,
    }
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

fn render_at(state: &mut AppState, width: u16, height: u16) -> String {
    let _ = reduce(state, Action::Resize(width, height));
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    terminal.draw(|f| render(f, state)).expect("draw");
    buffer_to_text(terminal.backend().buffer())
}

#[test]
fn speed_history_caps_at_60_tracks_peak_and_clears_on_completion() {
    let mut state = AppState::new(ThemeMode::Dark);
    let job_id = Uuid::from_u128(99);
    let ts: Timestamp = "2026-12-29T16:00:00Z".parse().expect("valid ts");
    state.downloads.jobs.push(DownloadJobRecord {
        id: job_id,
        provider_id: Uuid::from_u128(10),
        vod_id: "v1".to_owned(),
        title: "Sample Film".to_owned(),
        season_number: None,
        episode_number: None,
        language: Some("English".to_owned()),
        quality: QualityHeight::new(1080).expect("1080"),
        container: app_domain::subtitle::OutputContainer::Mp4,
        output_path: PathBuf::from("D:/Downloads/Sample.mp4"),
        duration_secs: None,
        status: DownloadStatus::Downloading,
        error_message: None,
        subtitle_summary: None,
        subtitle_warning: None,
        resume_spec: None,
        downloaded_bytes: 0,
        total_bytes: Some(1_000_000_000),
        resumable: true,
        part_dir_name: None,
        paused_at: None,
        created_at: ts,
        updated_at: ts,
    });

    for i in 1_u64..=75 {
        let _ = reduce(
            &mut state,
            Action::DownloadEvent(DownloadEvent::Progress(DownloadProgress {
                job_id,
                bytes_downloaded: i * 1_000_000,
                total_bytes: Some(1_000_000_000),
                segments_completed: None,
                segments_total: None,
                active_connections: 8,
                target_connections: 8,
                chunks_completed: 2,
                chunks_total: Some(8),
                chunk_states: vec![ChunkVisualState::Active],
                speed_bytes_per_sec: i * 1024 * 1024,
                eta_secs: Some(10),
                throttle_notice: None,
            })),
        );
    }

    let hist = state
        .downloads
        .speed_history
        .get(&job_id)
        .expect("history present");
    assert_eq!(hist.len(), 60, "history must cap at 60 samples");
    assert_eq!(
        hist.front().copied(),
        Some(16 * 1024),
        "oldest kept sample should be #16"
    );
    assert_eq!(
        state.downloads.peak_speed_bytes_per_sec(&job_id),
        75 * 1024 * 1024
    );

    let _ = reduce(
        &mut state,
        Action::DownloadEvent(DownloadEvent::Completed {
            job_id,
            output_path: PathBuf::from("D:/Downloads/Sample.mp4"),
            duration_secs: 120.0,
            verified_existing: false,
        }),
    );
    assert!(!state.downloads.speed_history.contains_key(&job_id));
}

#[test]
fn library_loading_skeleton_state() {
    let mut state = AppState::new(ThemeMode::Dark);
    let p = demo_provider();
    state.active_provider_id = Some(p.id);
    state.providers = vec![p];
    state.library.is_loading = true;
    let rendered = render_at(&mut state, 140, 40);
    assert!(
        rendered.contains('█'),
        "loading skeleton must render block bars"
    );
    insta::assert_snapshot!("library_loading_skeleton_state", rendered);
}

#[test]
fn library_first_run_welcome_card_and_click_target() {
    let mut state = AppState::new(ThemeMode::Dark);
    state.active_tab = ActiveTab::Library;
    let rendered = render_at(&mut state, 140, 40);
    assert!(rendered.contains("Welcome to Fedelm"));
    assert!(rendered.contains("Add Stalker Portal (n)"));
    insta::assert_snapshot!("library_first_run_welcome_card", rendered);

    let (row_idx, line) = rendered
        .lines()
        .enumerate()
        .find(|(_, l)| l.contains("Add Stalker Portal (n)"))
        .expect("welcome CTA row");
    let byte_col = line.find("Add Stalker Portal (n)").expect("CTA byte col");
    let col_idx = line[..byte_col].chars().count();
    let _ = reduce(
        &mut state,
        Action::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: u16::try_from(col_idx).expect("u16"),
            row: u16::try_from(row_idx).expect("u16"),
            modifiers: KeyModifiers::NONE,
        }),
    );
    assert!(matches!(state.modal, Some(ModalState::ProviderForm(_))));
}

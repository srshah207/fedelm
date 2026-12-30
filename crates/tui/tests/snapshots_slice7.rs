//! WHAT: `TestBackend` + `insta` snapshots and reducer tests for Slice 7 subtitle UI.
//! WHY:  Locks `SubtitleSettingsModal`, quota pill, masked key, and compact `Container / Subs` row.
//! FLOW: Seeded `AppState` -> `reduce()` / `render()` -> Assertions & `insta::assert_snapshot!`.

use std::path::PathBuf;

use app_domain::device_profile::{DeviceIdentitySummary, DeviceProfile, SecretPatch};
use app_domain::download::FfmpegCapabilities;
use app_domain::provider::{ProviderProfile, SecretBackend, TestStatus};
use app_domain::subtitle::{
    OpenSubtitlesStatus, OutputContainer, SubtitleLanguage, SubtitlePolicy, SubtitleSettings,
};
use app_domain::value_objects::{PortalUrl, QualityHeight};
use app_domain::vod::{MediaFile, VodItem, VodKind};
use app_tui::action::{Action, Effect, PendingSubtitleEffect};
use app_tui::download_options::DownloadOptionsState;
use app_tui::reducer::reduce;
use app_tui::render;
use app_tui::state::{ActiveTab, AppState, ModalState};
use app_tui::subtitle_form::SubtitleSettingsFormState;
use app_tui::theme::ThemeMode;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use jiff::Timestamp;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::Terminal;
use uuid::Uuid;

fn seeded_state() -> (AppState, ProviderProfile) {
    let mut state = AppState::new(ThemeMode::Dark);
    state.os_hint = "macos";
    let ts: Timestamp = "2026-12-29T10:00:00Z".parse().expect("valid ts");
    let p = ProviderProfile {
        id: Uuid::from_u128(1),
        name: "Living Room".to_owned(),
        portal_url: PortalUrl::parse("https://portal.example.test/server/load.php", false)
            .expect("valid url"),
        allow_insecure_http: false,
        secret_backend: SecretBackend::Keyring,
        has_portal_auth: false,
        portal_username: None,
        default_language: Some("English".to_owned()),
        default_quality: QualityHeight::new(1080).expect("valid height"),
        default_output_dir: Some(PathBuf::from("D:/Downloads")),
        max_connections: 8,
        max_concurrent_jobs: 2,
        chunk_size_mb: 4,
        device_profile: DeviceProfile::default(),
        identity_summary: DeviceIdentitySummary::default(),
        is_active: true,
        last_test_status: Some(TestStatus::Ok),
        last_test_latency_ms: Some(42),
        last_test_message: None,
        last_tested_at: Some(ts),
        created_at: ts,
        updated_at: ts,
    };
    state.active_provider_id = Some(p.id);
    state.providers = vec![p.clone()];
    state.ffmpeg_caps = Some(FfmpegCapabilities {
        ffmpeg_path: Some(PathBuf::from("ffmpeg")),
        ffprobe_path: Some(PathBuf::from("ffprobe")),
    });
    state.subtitle_settings = SubtitleSettings {
        default_container: OutputContainer::Mp4,
        policy: SubtitlePolicy::FallbackToOpenSubtitles,
        preferred_languages: vec![
            SubtitleLanguage::parse("eng").expect("eng"),
            SubtitleLanguage::parse("hin").expect("hin"),
        ],
        opensubtitles_enabled: true,
        opensubtitles_username: Some("demo_user".to_owned()),
        opensubtitles_has_api_key: true,
        opensubtitles_has_password: false,
        opensubtitles_remaining_quota: Some(18),
        ..SubtitleSettings::default()
    };
    (state, p)
}

fn render_at(state: &mut AppState, width: u16, height: u16) -> String {
    let _ = reduce(state, Action::Resize(width, height));
    let backend = TestBackend::new(width, height);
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
fn subtitle_settings_modal_with_quota_and_masked_key() {
    let (mut state, _) = seeded_state();
    state.active_tab = ActiveTab::Providers;
    let mut form = SubtitleSettingsFormState::from_settings(&state.subtitle_settings);
    form.api_key_input.insert_str("test-api-key-placeholder");
    form.test_status = Some("API key verified (0 credits used)".to_owned());
    state.modal = Some(ModalState::SubtitleSettings(Box::new(form)));
    let rendered = render_at(&mut state, 140, 40);
    assert!(
        !rendered.contains("test-api-key-placeholder"),
        "API key must remain masked!"
    );
    insta::assert_snapshot!(
        "subtitle_settings_modal_with_quota_and_masked_key",
        rendered
    );
}

#[test]
fn download_options_modal_with_container_and_subs() {
    let (mut state, p) = seeded_state();
    let vod = VodItem {
        id: "v1".to_owned(),
        name: "Shaque: Trust No One".to_owned(),
        kind: VodKind::Series,
        year: Some(2024),
        rating: Some(8.2),
        genres: vec!["Thriller".to_owned()],
        director: None,
        actors: vec![],
        description: None,
        poster_url: None,
        added_at: None,
        cmd: None,
        legacy_series_episodes: vec![],
        imdb_id: None,
        tmdb_id: None,
    };
    state.library.items = vec![vod.clone()];
    let f = MediaFile {
        id: "f1".to_owned(),
        video_id: "v1".to_owned(),
        series_id: "e1".to_owned(),
        name: "1080p".to_owned(),
        cmd: "cmd1".to_owned(),
        protocol: "hls".to_owned(),
        quality: Some(QualityHeight::new(1080).expect("h")),
    };
    let opts = DownloadOptionsState::for_series(&p, vod, 1, vec![(1, 1, Some(f))])
        .with_subtitle_settings(&state.subtitle_settings);
    state.modal = Some(ModalState::DownloadOptions(Box::new(opts)));
    insta::assert_snapshot!(
        "download_options_modal_with_container_and_subs",
        render_at(&mut state, 140, 40)
    );
}

#[test]
fn providers_tab_shift_s_opens_modal_tests_key_and_saves_keep_patch() {
    let (mut state, _) = seeded_state();
    state.active_tab = ActiveTab::Providers;

    let effects = reduce(
        &mut state,
        Action::Key(KeyEvent::new_with_kind(
            KeyCode::Char('S'),
            KeyModifiers::SHIFT,
            KeyEventKind::Press,
        )),
    );
    assert_eq!(effects, vec![Effect::LoadSubtitleSettings]);
    assert!(matches!(state.modal, Some(ModalState::SubtitleSettings(_))));

    let test_eff = reduce(
        &mut state,
        Action::Key(KeyEvent::new_with_kind(
            KeyCode::Char('t'),
            KeyModifiers::CONTROL,
            KeyEventKind::Press,
        )),
    );
    assert_eq!(test_eff, vec![Effect::TestOpenSubtitles]);
    let _ = state.pending_subtitles.pop_front();
    let _ = reduce(
        &mut state,
        Action::OpenSubtitlesTested(Ok(OpenSubtitlesStatus {
            ok: true,
            remaining_quota: Some(14),
            allowed_quota: Some(20),
            reset_at: None,
            message: "Connected · 14/20".to_owned(),
        })),
    );

    let save_eff = reduce(
        &mut state,
        Action::Key(KeyEvent::new_with_kind(
            KeyCode::Char('s'),
            KeyModifiers::CONTROL,
            KeyEventKind::Press,
        )),
    );
    assert_eq!(save_eff, vec![Effect::SaveSubtitleSettings]);
    match state.pending_subtitles.pop_front().expect("pending save") {
        PendingSubtitleEffect::Save {
            settings,
            api_key_patch,
            password_patch,
        } => {
            assert_eq!(settings.opensubtitles_remaining_quota, Some(14));
            assert!(matches!(api_key_patch, SecretPatch::Keep));
            assert!(matches!(password_patch, SecretPatch::Keep));
        }
        other => panic!("expected Save, got {other:?}"),
    }
}

#[test]
fn clicking_providers_subs_pill_opens_subtitle_settings_modal() {
    let (mut state, _) = seeded_state();
    state.active_tab = ActiveTab::Providers;
    let medium = render_at(&mut state, 100, 32);
    assert!(
        medium.contains("Subs (S)") && medium.contains("Delete (x)"),
        "100x32 providers toolbar must show Subs (S) and Delete (x) without truncation:\n{medium}"
    );
    let rendered = render_at(&mut state, 140, 40);
    let (row_idx, line) = rendered
        .lines()
        .enumerate()
        .find(|(_, l)| l.contains("Subs (S)"))
        .expect("toolbar must show Subs (S) pill");
    let byte_col = line.find("Subs (S)").expect("col");
    let col_idx = line[..byte_col].chars().count();
    let effects = reduce(
        &mut state,
        Action::Mouse(crossterm::event::MouseEvent {
            kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
            column: u16::try_from(col_idx).expect("col u16"),
            row: u16::try_from(row_idx).expect("row u16"),
            modifiers: KeyModifiers::NONE,
        }),
    );
    assert_eq!(effects, vec![Effect::LoadSubtitleSettings]);
    assert!(matches!(state.modal, Some(ModalState::SubtitleSettings(_))));
}

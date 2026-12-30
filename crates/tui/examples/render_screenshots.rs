//! WHAT: Example binary exporting 6 real macOS-framed SVG screenshots from `app_tui::render`.
//! WHY:  Keeps README/social visuals 100% synced with the actual Ratatui UI with zero binary bloat.
//! FLOW: Seeded `AppState` -> `TestBackend` -> `svg_export::buffer_to_macos_svg` -> `assets/screenshots/`.

use std::fs;
use std::path::PathBuf;

use app_domain::chunk_planner::ChunkVisualState;
use app_domain::device_profile::{DeviceIdentitySummary, DevicePreset, DeviceProfile};
use app_domain::download::{
    DownloadJobRecord, DownloadProgress, DownloadStatus, FfmpegCapabilities,
};
use app_domain::provider::{
    DiagnosticStage, DiagnosticStatus, DiagnosticStepUpdate, ProviderProfile, SecretBackend,
    TestStatus,
};
use app_domain::subtitle::{OutputContainer, SubtitleLanguage, SubtitlePolicy, SubtitleSettings};
use app_domain::value_objects::{PortalUrl, QualityHeight};
use app_domain::vod::{Category, VodItem, VodKind};
use app_tui::action::Action;
use app_tui::provider_form::{ProviderFormState, ProviderFormTab};
use app_tui::reducer::reduce;
use app_tui::render;
use app_tui::state::{ActiveTab, AppState, ModalState, TestConnectionModalState};
use app_tui::subtitle_form::SubtitleSettingsFormState;
use app_tui::svg_export::buffer_to_macos_svg;
use app_tui::theme::ThemeMode;
use jiff::Timestamp;
use ratatui::backend::TestBackend;
use ratatui::Terminal;
use uuid::Uuid;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("assets")
        .join("screenshots");
    fs::create_dir_all(&out_dir)?;

    let scenes: Vec<(&str, &str, u16, u16, bool, AppState)> = vec![
        (
            "hero-library-dark.svg",
            "fedelm — Library (Studio Dark)",
            140,
            38,
            false,
            hero_library_state(ThemeMode::Dark),
        ),
        (
            "hero-library-light.svg",
            "fedelm — Library (Studio Light)",
            140,
            38,
            true,
            hero_library_state(ThemeMode::Light),
        ),
        (
            "downloads-parallel-sparkline-dark.svg",
            "fedelm — Downloads & Live Sparkline",
            140,
            36,
            false,
            downloads_sparkline_state(),
        ),
        (
            "device-identity-modal-dark.svg",
            "fedelm — Device Identity Preferences",
            140,
            36,
            false,
            device_identity_state(),
        ),
        (
            "test-connection-live-dark.svg",
            "fedelm — 5-Stage Connection Diagnostics",
            140,
            34,
            false,
            test_connection_state(),
        ),
        (
            "palette-and-subtitles-dark.svg",
            "fedelm — OpenSubtitles & Soft Subtitles",
            140,
            36,
            false,
            subtitle_modal_state(),
        ),
    ];

    for (file, title, w, h, light, mut state) in scenes {
        let _ = reduce(&mut state, Action::Resize(w, h));
        let backend = TestBackend::new(w, h);
        let mut terminal = Terminal::new(backend)?;
        terminal.draw(|frame| render(frame, &mut state))?;
        let svg = buffer_to_macos_svg(terminal.backend().buffer(), title, light);
        let path = out_dir.join(file);
        fs::write(&path, &svg)?;
        println!("wrote {} ({} bytes)", path.display(), svg.len());
    }
    Ok(())
}

fn seeded_base(mode: ThemeMode) -> (AppState, ProviderProfile, Timestamp) {
    let mut state = AppState::new(mode);
    state.os_hint = "macos";
    let ts: Timestamp = "2026-12-29T16:00:00Z"
        .parse()
        .unwrap_or_else(|_| Timestamp::now());
    let q2160 = QualityHeight::new(2160).unwrap_or_else(|_| unreachable!());
    let q1080 = QualityHeight::new(1080).unwrap_or_else(|_| unreachable!());
    let p1 = ProviderProfile {
        id: Uuid::from_u128(1),
        name: "Living Room 4K".to_owned(),
        portal_url: PortalUrl::parse("https://demo.fedelm.invalid/server/load.php", false)
            .unwrap_or_else(|_| unreachable!()),
        allow_insecure_http: false,
        secret_backend: SecretBackend::Keyring,
        has_portal_auth: false,
        portal_username: None,
        default_language: Some("English".to_owned()),
        default_quality: q2160,
        default_output_dir: Some(PathBuf::from("Downloads/Fedelm")),
        max_connections: 8,
        max_concurrent_jobs: 2,
        chunk_size_mb: 4,
        device_profile: DeviceProfile::from_preset(DevicePreset::Mag524),
        identity_summary: DeviceIdentitySummary {
            has_serial_number: true,
            has_device_id: true,
            has_device_id2: false,
            has_signature: false,
        },
        is_active: true,
        last_test_status: Some(TestStatus::Ok),
        last_test_latency_ms: Some(38),
        last_test_message: None,
        last_tested_at: Some(ts),
        created_at: ts,
        updated_at: ts,
    };
    let p2 = ProviderProfile {
        id: Uuid::from_u128(2),
        name: "Studio Backup".to_owned(),
        portal_url: PortalUrl::parse("https://backup.fedelm.invalid/server/load.php", false)
            .unwrap_or_else(|_| unreachable!()),
        default_quality: q1080,
        max_connections: 4,
        is_active: false,
        last_test_latency_ms: Some(61),
        ..p1.clone()
    };
    state.active_provider_id = Some(p1.id);
    state.providers = vec![p1.clone(), p2];
    state.ffmpeg_caps = Some(FfmpegCapabilities {
        ffmpeg_path: Some(PathBuf::from("ffmpeg")),
        ffprobe_path: Some(PathBuf::from("ffprobe")),
    });
    state.library.categories = ["*", "Web Series", "4K Sci-Fi", "Documentaries", "Anime"]
        .into_iter()
        .map(|name| Category {
            id: name.to_owned(),
            title: if name == "*" {
                "All Categories".to_owned()
            } else {
                name.to_owned()
            },
            alias: name.to_lowercase(),
            censored: false,
        })
        .collect();
    state.library.items = demo_items();
    state.library.total_items = state.library.items.len() as u64;
    state.subtitle_settings = SubtitleSettings {
        default_container: OutputContainer::Mp4,
        policy: SubtitlePolicy::FallbackToOpenSubtitles,
        preferred_languages: vec![
            SubtitleLanguage::parse("eng").unwrap_or_else(|_| unreachable!()),
            SubtitleLanguage::parse("hin").unwrap_or_else(|_| unreachable!()),
        ],
        opensubtitles_enabled: true,
        opensubtitles_username: Some("demo_viewer".to_owned()),
        opensubtitles_has_api_key: true,
        opensubtitles_has_password: false,
        opensubtitles_remaining_quota: Some(18),
        ..SubtitleSettings::default()
    };
    (state, p1, ts)
}

fn demo_items() -> Vec<VodItem> {
    let mk =
        |id: &str, name: &str, kind: VodKind, year: u16, rating: f32, g: &str, d: &str| VodItem {
            id: id.to_owned(),
            name: name.to_owned(),
            kind,
            year: Some(year),
            rating: Some(rating),
            genres: vec![g.to_owned()],
            director: Some("N. Takahashi".to_owned()),
            actors: vec!["A. Rao".to_owned(), "M. Sato".to_owned()],
            description: Some(d.to_owned()),
            poster_url: None,
            added_at: Some("2026-12-28".to_owned()),
            cmd: None,
            legacy_series_episodes: Vec::new(),
            imdb_id: None,
            tmdb_id: None,
        };
    vec![
        mk(
            "demo-1",
            "Orbital Signal",
            VodKind::Series,
            2026,
            9.1,
            "Web Series",
            "Deep-space telemetry engineers decode a repeating beacon from Lagrange point L4.",
        ),
        mk(
            "demo-2",
            "Sintel (4K Remaster)",
            VodKind::Movie,
            2024,
            8.7,
            "4K Sci-Fi",
            "Public-domain open movie classic remastered for HDR calibration.",
        ),
        mk(
            "demo-3",
            "Harbor Watch",
            VodKind::Series,
            2025,
            8.4,
            "Web Series",
            "Coastline investigators trace a vanished freighter through monsoon nights.",
        ),
        mk(
            "demo-4",
            "Kepler Drift",
            VodKind::Movie,
            2026,
            8.9,
            "4K Sci-Fi",
            "A solo navigator slingshots past a binary star using analog charts.",
        ),
        mk(
            "demo-5",
            "Cloudline Express",
            VodKind::Movie,
            2025,
            8.8,
            "Anime",
            "Courier pilots race high-altitude winds aboard solar gliders.",
        ),
        mk(
            "demo-6",
            "Glass Archipelago",
            VodKind::Movie,
            2025,
            8.6,
            "Documentaries",
            "Underwater cinematography exploring bioluminescent kelp forests.",
        ),
    ]
}

fn make_job(
    id: u128,
    vod_id: &str,
    title: &str,
    status: DownloadStatus,
    subs: Option<&str>,
    ts: Timestamp,
) -> DownloadJobRecord {
    DownloadJobRecord {
        id: Uuid::from_u128(id),
        provider_id: Uuid::from_u128(1),
        vod_id: vod_id.to_owned(),
        title: title.to_owned(),
        season_number: Some(1),
        episode_number: Some(1),
        language: Some("English".to_owned()),
        quality: QualityHeight::new(2160).unwrap_or_else(|_| unreachable!()),
        container: OutputContainer::Mp4,
        output_path: PathBuf::from(format!("Downloads/Fedelm/{title}.mp4")),
        duration_secs: (status == DownloadStatus::Completed).then_some(2540.0),
        status,
        error_message: None,
        subtitle_summary: subs.map(str::to_owned),
        subtitle_warning: None,
        resume_spec: None,
        downloaded_bytes: 540_000_000,
        total_bytes: Some(1_000_000_000),
        resumable: true,
        part_dir_name: None,
        paused_at: (status == DownloadStatus::Paused).then_some(ts),
        created_at: ts,
        updated_at: ts,
    }
}

fn hero_library_state(mode: ThemeMode) -> AppState {
    let (mut state, _, ts) = seeded_base(mode);
    let active = make_job(
        10,
        "demo-2",
        "Sintel (4K Remaster)",
        DownloadStatus::Downloading,
        None,
        ts,
    );
    let done = make_job(
        11,
        "demo-1",
        "Orbital Signal S01E01",
        DownloadStatus::Completed,
        Some("eng (mov_text), hin (OpenSubtitles)"),
        ts,
    );
    state.downloads.live_progress.insert(
        active.id,
        DownloadProgress {
            job_id: active.id,
            bytes_downloaded: 680_000_000,
            total_bytes: Some(1_000_000_000),
            segments_completed: None,
            segments_total: None,
            active_connections: 8,
            target_connections: 8,
            chunks_completed: 11,
            chunks_total: Some(16),
            chunk_states: vec![ChunkVisualState::Done, ChunkVisualState::Active],
            speed_bytes_per_sec: 21_400_000,
            eta_secs: Some(15),
            throttle_notice: None,
        },
    );
    state.downloads.jobs = vec![active, done];
    state
}

fn downloads_sparkline_state() -> AppState {
    let (mut state, _, ts) = seeded_base(ThemeMode::Dark);
    state.active_tab = ActiveTab::Downloads;
    let active = make_job(
        20,
        "demo-1",
        "Orbital Signal S01E01",
        DownloadStatus::Downloading,
        None,
        ts,
    );
    let paused = make_job(
        21,
        "demo-1",
        "Orbital Signal S01E02",
        DownloadStatus::Paused,
        None,
        ts,
    );
    let done = make_job(
        22,
        "demo-2",
        "Sintel (4K Remaster)",
        DownloadStatus::Completed,
        Some("eng (mov_text), hin (OpenSubtitles)"),
        ts,
    );
    let mut chunks = vec![ChunkVisualState::Done; 16];
    chunks.extend(vec![ChunkVisualState::Active; 5]);
    chunks.push(ChunkVisualState::Retrying);
    chunks.extend(vec![ChunkVisualState::Pending; 10]);
    state.downloads.live_progress.insert(
        active.id,
        DownloadProgress {
            job_id: active.id,
            bytes_downloaded: 640_000_000,
            total_bytes: Some(1_000_000_000),
            segments_completed: None,
            segments_total: None,
            active_connections: 4,
            target_connections: 8,
            chunks_completed: 16,
            chunks_total: Some(32),
            chunk_states: chunks,
            speed_bytes_per_sec: 14_800_000,
            eta_secs: Some(24),
            throttle_notice: Some("HTTP 429: AIMD step-down 8 -> 4 conns".to_owned()),
        },
    );
    for kbps in [
        8_400_u64, 11_200, 14_500, 18_000, 20_400, 22_800, 24_100, 23_400, 21_900, 23_100, 22_500,
        24_000, 19_600, 16_200, 15_400, 14_800,
    ] {
        state.downloads.record_speed_sample(active.id, kbps * 1024);
    }
    state.downloads.jobs = vec![active, paused, done];
    state
}

fn device_identity_state() -> AppState {
    let (mut state, p, _) = seeded_base(ThemeMode::Dark);
    state.active_tab = ActiveTab::Providers;
    let mut form = ProviderFormState::for_edit(&p);
    form.active_tab = ProviderFormTab::DeviceIdentity;
    state.modal = Some(ModalState::ProviderForm(Box::new(form)));
    state
}

fn test_connection_state() -> AppState {
    let (mut state, _, _) = seeded_base(ThemeMode::Dark);
    state.active_tab = ActiveTab::Providers;
    let mut modal = TestConnectionModalState::new("Living Room 4K");
    for (stage, status, ms, detail) in [
        (
            DiagnosticStage::EndpointValidation,
            DiagnosticStatus::Passed,
            Some(12),
            "HTTPS endpoint valid",
        ),
        (
            DiagnosticStage::NetworkReachability,
            DiagnosticStatus::Passed,
            Some(22),
            "Portal reachable (HTTP 200)",
        ),
        (
            DiagnosticStage::StbHandshake,
            DiagnosticStatus::Passed,
            Some(31),
            "MAG524 token issued (RAM-only)",
        ),
        (
            DiagnosticStage::ProfileAndAuth,
            DiagnosticStatus::Passed,
            Some(28),
            "Account verified · active",
        ),
        (
            DiagnosticStage::CatalogProbe,
            DiagnosticStatus::Running,
            None,
            "Indexing VOD genres...",
        ),
    ] {
        modal.apply_step(DiagnosticStepUpdate {
            stage,
            status,
            latency_ms: ms,
            detail: Some(detail.to_owned()),
        });
    }
    state.modal = Some(ModalState::TestConnection(Box::new(modal)));
    state
}

fn subtitle_modal_state() -> AppState {
    let (mut state, _, _) = seeded_base(ThemeMode::Dark);
    state.active_tab = ActiveTab::Providers;
    let mut form = SubtitleSettingsFormState::from_settings(&state.subtitle_settings);
    form.api_key_input.insert_str("test-api-key-placeholder");
    form.test_status = Some("Connected · 0 credits used".to_owned());
    state.modal = Some(ModalState::SubtitleSettings(Box::new(form)));
    state
}

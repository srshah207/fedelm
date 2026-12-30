//! WHAT: `TestBackend` + `insta` visual snapshots for Slice 6B downloads UI and modal sheets.
//! WHY:  Locks download options, `FFmpeg` missing warning, IDM chunk bars, history, and activity bar.
//! FLOW: Seeded `AppState` -> `render()` onto `TestBackend` -> `insta::assert_snapshot!`.

use std::path::PathBuf;

use app_domain::chunk_planner::ChunkVisualState;
use app_domain::device_profile::{DeviceIdentitySummary, DeviceProfile};
use app_domain::download::{
    DownloadJobRecord, DownloadProgress, DownloadStatus, FfmpegCapabilities,
};
use app_domain::provider::{ProviderProfile, SecretBackend, TestStatus};
use app_domain::value_objects::{PortalUrl, QualityHeight};
use app_domain::vod::{MediaFile, VodItem, VodKind};
use app_tui::action::Action;
use app_tui::download_options::DownloadOptionsState;
use app_tui::reducer::reduce;
use app_tui::render;
use app_tui::state::{ActiveTab, AppState, ModalState};
use app_tui::theme::ThemeMode;
use jiff::Timestamp;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::Terminal;
use uuid::Uuid;

fn seeded_state(ffmpeg_ready: bool) -> (AppState, ProviderProfile, Timestamp) {
    let mut state = AppState::new(ThemeMode::Dark);
    state.os_hint = "macos";
    let ts: Timestamp = "2026-12-28T20:00:00Z".parse().expect("valid ts");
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
    state.ffmpeg_caps = Some(if ffmpeg_ready {
        FfmpegCapabilities {
            ffmpeg_path: Some(PathBuf::from("ffmpeg")),
            ffprobe_path: Some(PathBuf::from("ffprobe")),
        }
    } else {
        FfmpegCapabilities {
            ffmpeg_path: None,
            ffprobe_path: None,
        }
    });
    (state, p, ts)
}

fn series_vod() -> VodItem {
    VodItem {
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
    }
}

fn sample_series_modal(provider: &ProviderProfile) -> DownloadOptionsState {
    let f = |id: &str, ep: &str| {
        Some(MediaFile {
            id: id.to_owned(),
            video_id: "v1".to_owned(),
            series_id: ep.to_owned(),
            name: "1080p".to_owned(),
            cmd: format!("cmd_{id}"),
            protocol: "hls".to_owned(),
            quality: Some(QualityHeight::new(1080).expect("valid height")),
        })
    };
    DownloadOptionsState::for_series(
        provider,
        series_vod(),
        1,
        vec![
            (1, 1, f("f1", "e1")),
            (1, 2, f("f2", "e2")),
            (1, 3, f("f3", "e3")),
        ],
    )
}

fn job(
    id: u128,
    title: &str,
    status: DownloadStatus,
    err: Option<&str>,
    dur: Option<f64>,
    ts: Timestamp,
) -> DownloadJobRecord {
    DownloadJobRecord {
        id: Uuid::from_u128(id),
        provider_id: Uuid::from_u128(1),
        vod_id: "v1".to_owned(),
        title: title.to_owned(),
        season_number: Some(1),
        episode_number: Some(u32::try_from(id).unwrap_or(1)),
        language: Some("English".to_owned()),
        quality: QualityHeight::new(1080).expect("valid height"),
        container: app_domain::subtitle::OutputContainer::Mp4,
        output_path: PathBuf::from(format!("D:/Downloads/{title}.mp4")),
        duration_secs: dur,
        status,
        error_message: err.map(str::to_owned),
        subtitle_summary: None,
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
fn download_options_modal_series_with_ffmpeg_ready() {
    let (mut state, p, _) = seeded_state(true);
    state.library.items = vec![series_vod()];
    state.modal = Some(ModalState::DownloadOptions(Box::new(sample_series_modal(
        &p,
    ))));
    insta::assert_snapshot!(
        "download_options_modal_series_with_ffmpeg_ready",
        render_at(&mut state, 140, 40)
    );
}

#[test]
fn download_options_modal_ffmpeg_missing_warning() {
    let (mut state, p, _) = seeded_state(false);
    state.library.items = vec![series_vod()];
    state.modal = Some(ModalState::DownloadOptions(Box::new(sample_series_modal(
        &p,
    ))));
    insta::assert_snapshot!(
        "download_options_modal_ffmpeg_missing_warning",
        render_at(&mut state, 140, 40)
    );
}

#[test]
fn downloads_tab_idm_chunk_visualizer_active_and_throttled() {
    let (mut state, _, ts) = seeded_state(true);
    state.active_tab = ActiveTab::Downloads;
    let j1 = job(
        1,
        "Shaque S01E01",
        DownloadStatus::Downloading,
        None,
        None,
        ts,
    );
    let j2 = job(
        2,
        "Shaque S01E02",
        DownloadStatus::Downloading,
        None,
        None,
        ts,
    );
    let j3 = job(3, "Shaque S01E03", DownloadStatus::Queued, None, None, ts);
    let states = vec![
        ChunkVisualState::Done,
        ChunkVisualState::Done,
        ChunkVisualState::Done,
        ChunkVisualState::Done,
        ChunkVisualState::Active,
        ChunkVisualState::Active,
        ChunkVisualState::Retrying,
        ChunkVisualState::Pending,
    ];
    state.downloads.live_progress.insert(
        j1.id,
        DownloadProgress {
            job_id: j1.id,
            bytes_downloaded: 620_000_000,
            total_bytes: Some(1_000_000_000),
            segments_completed: None,
            segments_total: None,
            active_connections: 4,
            target_connections: 8,
            chunks_completed: 4,
            chunks_total: Some(8),
            chunk_states: states,
            speed_bytes_per_sec: 14_800_000,
            eta_secs: Some(18),
            throttle_notice: Some("429: stepped down 8 -> 4 conns".to_owned()),
        },
    );
    state.downloads.live_progress.insert(
        j2.id,
        DownloadProgress {
            job_id: j2.id,
            bytes_downloaded: 120_000_000,
            total_bytes: Some(400_000_000),
            segments_completed: Some(12),
            segments_total: Some(40),
            active_connections: 4,
            target_connections: 4,
            chunks_completed: 12,
            chunks_total: Some(40),
            chunk_states: vec![],
            speed_bytes_per_sec: 6_200_000,
            eta_secs: Some(45),
            throttle_notice: None,
        },
    );
    for kbps in [
        10_200_u64, 13_400, 17_800, 21_500, 23_100, 24_100, 22_400, 19_600, 16_200, 14_800,
    ] {
        state.downloads.record_speed_sample(j1.id, kbps * 1024);
    }
    for kbps in [4_800_u64, 5_200, 5_900, 6_400, 6_800, 6_300, 6_200] {
        state.downloads.record_speed_sample(j2.id, kbps * 1024);
    }
    state.downloads.jobs = vec![j1, j2, j3];
    insta::assert_snapshot!(
        "downloads_tab_idm_chunk_visualizer_active_and_throttled",
        render_at(&mut state, 140, 40)
    );
}

#[test]
fn downloads_tab_mixed_history_completed_failed_cancelled() {
    let (mut state, _, ts) = seeded_state(true);
    state.active_tab = ActiveTab::Downloads;
    let mut paused = job(4, "Shaque S01E04", DownloadStatus::Paused, None, None, ts);
    paused.downloaded_bytes = 312_000_000;
    paused.total_bytes = Some(580_000_000);
    state.downloads.jobs = vec![
        job(
            1,
            "Shaque S01E01",
            DownloadStatus::Completed,
            None,
            Some(2525.0),
            ts,
        ),
        paused,
        job(
            2,
            "Shaque S01E02",
            DownloadStatus::Failed,
            Some("HTTP 458: all connections in use"),
            None,
            ts,
        ),
        job(
            3,
            "Shaque S01E03",
            DownloadStatus::Cancelled,
            None,
            None,
            ts,
        ),
    ];
    insta::assert_snapshot!(
        "downloads_tab_mixed_history_completed_failed_cancelled",
        render_at(&mut state, 140, 40)
    );
}

#[test]
fn bottom_activity_bar_active_wide_and_compact() {
    let (mut state, _, ts) = seeded_state(true);
    let j1 = job(
        1,
        "Shaque S01E01",
        DownloadStatus::Downloading,
        None,
        None,
        ts,
    );
    let j2 = job(2, "Shaque S01E02", DownloadStatus::Queued, None, None, ts);
    let j3 = job(3, "Shaque S01E03", DownloadStatus::Queued, None, None, ts);
    state.downloads.live_progress.insert(
        j1.id,
        DownloadProgress {
            job_id: j1.id,
            bytes_downloaded: 620_000_000,
            total_bytes: Some(1_000_000_000),
            segments_completed: None,
            segments_total: None,
            active_connections: 8,
            target_connections: 8,
            chunks_completed: 5,
            chunks_total: Some(8),
            chunk_states: vec![ChunkVisualState::Done, ChunkVisualState::Active],
            speed_bytes_per_sec: 14_800_000,
            eta_secs: Some(18),
            throttle_notice: None,
        },
    );
    state.downloads.jobs = vec![j1, j2, j3];

    let wide = render_at(&mut state, 140, 12);
    let compact = render_at(&mut state, 70, 12);
    let wide_bar = wide.lines().nth(10).unwrap_or("");
    let compact_bar = compact.lines().nth(10).unwrap_or("");
    insta::assert_snapshot!(
        "bottom_activity_bar_active_wide_and_compact",
        format!("WIDE (140):\n{wide_bar}\nCOMPACT (70):\n{compact_bar}")
    );
}

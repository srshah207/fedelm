//! WHAT: Reducer unit tests for Slice 6B `DownloadOptionsModal` and `DownloadsView` actions.
//! WHY:  Guards pre-fill, FFmpeg/episode validation blocks, queueing, cancel/retry/clear, and progress.
//! FLOW: Seeded `AppState` -> `reduce()` key/event actions -> State & `Effect` assertions.

use std::path::PathBuf;

use app_domain::chunk_planner::ChunkVisualState;
use app_domain::device_profile::{DeviceIdentitySummary, DeviceProfile};
use app_domain::download::{
    DownloadEvent, DownloadJobRecord, DownloadProgress, DownloadStatus, FfmpegCapabilities,
};
use app_domain::provider::{ProviderProfile, SecretBackend, TestStatus};
use app_domain::value_objects::{PortalUrl, QualityHeight};
use app_domain::vod::{Episode, MediaFile, Season, VodItem, VodKind};
use app_tui::action::{Action, Effect};
use app_tui::reducer::reduce;
use app_tui::state::{ActiveTab, AppState, ModalState, SeriesDrillDown};
use app_tui::theme::ThemeMode;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use jiff::Timestamp;
use uuid::Uuid;

fn press(code: KeyCode) -> Action {
    Action::Key(KeyEvent::new_with_kind(
        code,
        KeyModifiers::NONE,
        KeyEventKind::Press,
    ))
}

fn ctrl(ch: char) -> Action {
    Action::Key(KeyEvent::new_with_kind(
        KeyCode::Char(ch),
        KeyModifiers::CONTROL,
        KeyEventKind::Press,
    ))
}

fn seeded_state(ffmpeg_ready: bool) -> (AppState, ProviderProfile, Timestamp) {
    let mut state = AppState::new(ThemeMode::Dark);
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
        default_quality: QualityHeight::new(720).expect("valid height"),
        default_output_dir: Some(PathBuf::from("D:/Downloads")),
        max_connections: 6,
        max_concurrent_jobs: 2,
        chunk_size_mb: 4,
        device_profile: DeviceProfile::default(),
        identity_summary: DeviceIdentitySummary::default(),
        is_active: true,
        last_test_status: Some(TestStatus::Ok),
        last_test_latency_ms: Some(32),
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

fn sample_series_drill() -> SeriesDrillDown {
    let vod = VodItem {
        id: "v1".to_owned(),
        name: "Shaque".to_owned(),
        kind: VodKind::Series,
        year: Some(2024),
        rating: Some(8.4),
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
    let mut drill = SeriesDrillDown::new(vod);
    drill.seasons.push(Season {
        id: "s1".to_owned(),
        video_id: "v1".to_owned(),
        name: "Season 1".to_owned(),
        number: 1,
    });
    let ep1 = Episode {
        id: "e1".to_owned(),
        video_id: "v1".to_owned(),
        season_id: "s1".to_owned(),
        number: 1,
        name: "Pilot".to_owned(),
        cmd: "cmd_e1".to_owned(),
        protocol: "hls".to_owned(),
    };
    let ep2 = Episode {
        id: "e2".to_owned(),
        video_id: "v1".to_owned(),
        season_id: "s1".to_owned(),
        number: 2,
        name: "Signal".to_owned(),
        cmd: "cmd_e2".to_owned(),
        protocol: "hls".to_owned(),
    };
    drill.selected_episode_ids.insert("e1".to_owned());
    drill.selected_episode_ids.insert("e2".to_owned());
    drill
        .episodes_by_season
        .insert("s1".to_owned(), vec![ep1, ep2]);
    drill.files_by_episode.insert(
        "e1".to_owned(),
        vec![MediaFile {
            id: "f1".to_owned(),
            video_id: "v1".to_owned(),
            series_id: "e1".to_owned(),
            name: "1080p English".to_owned(),
            cmd: "cmd_f1".to_owned(),
            protocol: "hls".to_owned(),
            quality: Some(QualityHeight::new(1080).expect("valid height")),
        }],
    );
    drill
}

fn sample_job(id: u128, status: DownloadStatus, ts: Timestamp) -> DownloadJobRecord {
    DownloadJobRecord {
        id: Uuid::from_u128(id),
        provider_id: Uuid::from_u128(1),
        vod_id: "v1".to_owned(),
        title: "Shaque S01E01".to_owned(),
        season_number: Some(1),
        episode_number: Some(1),
        language: Some("English".to_owned()),
        quality: QualityHeight::new(1080).expect("valid height"),
        container: app_domain::subtitle::OutputContainer::Mp4,
        output_path: PathBuf::from("D:/Downloads/Shaque/Season 01/Shaque S01E01.mp4"),
        duration_secs: None,
        status,
        error_message: None,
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

#[test]
fn download_modal_prefills_provider_defaults_and_queues_movie() {
    let (mut state, _, _) = seeded_state(true);
    state.library.items.push(VodItem {
        id: "m1".to_owned(),
        name: "Dune Part Two".to_owned(),
        kind: VodKind::Movie,
        year: Some(2024),
        rating: Some(8.6),
        genres: vec![],
        director: None,
        actors: vec![],
        description: None,
        poster_url: None,
        added_at: None,
        cmd: Some("ffmpeg http://cdn.example.test/dune.mp4".to_owned()),
        legacy_series_episodes: vec![],
        imdb_id: None,
        tmdb_id: None,
    });

    let effects = reduce(&mut state, press(KeyCode::Char('d')));
    assert_eq!(effects, []);
    let Some(ModalState::DownloadOptions(opts)) = &state.modal else {
        panic!("expected DownloadOptions modal");
    };
    assert_eq!(opts.quality, 720);
    assert_eq!(opts.max_connections, 6);
    assert_eq!(opts.language_value(), Some("English".to_owned()));
    assert_eq!(opts.output_dir_value(), "D:/Downloads");

    let effects = reduce(&mut state, ctrl('s'));
    assert_eq!(effects, vec![Effect::EnqueueDownloads]);
    assert!(state.modal.is_none());
    let queued = state
        .pending_downloads
        .pop_front()
        .expect("pending requests");
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].show_title, "Dune Part Two");
    assert_eq!(queued[0].quality.get(), 720);
    assert_eq!(queued[0].season_number, None);
}

#[test]
fn download_modal_blocks_invalid_episode_range_and_missing_ffmpeg() {
    let (mut state, _, _) = seeded_state(false);
    state.library.drill_down = Some(sample_series_drill());

    let _ = reduce(&mut state, press(KeyCode::Char('d')));
    let effects = reduce(&mut state, ctrl('s'));
    assert!(effects.is_empty(), "missing ffmpeg must block enqueue");
    assert!(matches!(state.modal, Some(ModalState::DownloadOptions(_))));

    state.ffmpeg_caps = Some(FfmpegCapabilities {
        ffmpeg_path: Some(PathBuf::from("ffmpeg")),
        ffprobe_path: Some(PathBuf::from("ffprobe")),
    });
    if let Some(ModalState::DownloadOptions(opts)) = &mut state.modal {
        opts.set_episode_range("5-2");
        opts.refresh_validation();
        assert!(opts.validation_error.is_some());
    }
    let effects = reduce(&mut state, ctrl('s'));
    assert!(effects.is_empty(), "invalid range must block enqueue");
}

#[test]
fn downloads_tab_actions_pause_cancel_resume_discard_and_clear() {
    let (mut state, _, ts) = seeded_state(true);
    state.active_tab = ActiveTab::Downloads;
    let active_job = sample_job(10, DownloadStatus::Downloading, ts);
    let paused_job = sample_job(11, DownloadStatus::Paused, ts);
    let done_job = sample_job(12, DownloadStatus::Completed, ts);
    state.downloads.jobs = vec![active_job.clone(), paused_job.clone(), done_job];

    assert_eq!(
        reduce(&mut state, press(KeyCode::Char('p'))),
        vec![Effect::PauseDownload(active_job.id)]
    );
    assert_eq!(
        reduce(&mut state, press(KeyCode::Char('c'))),
        vec![Effect::CancelDownload {
            job_id: active_job.id,
            discard: false,
        }]
    );

    let _ = reduce(&mut state, press(KeyCode::Char('j')));
    assert_eq!(
        reduce(&mut state, press(KeyCode::Char('r'))),
        vec![Effect::ResumeDownload(paused_job.id)]
    );

    // X opens destructive confirmation before deleting partial workspace.
    assert_eq!(reduce(&mut state, press(KeyCode::Char('X'))), []);
    assert!(matches!(
        state.modal,
        Some(ModalState::ConfirmDiscardDownload { job_id, .. }) if job_id == paused_job.id
    ));
    assert_eq!(
        reduce(&mut state, press(KeyCode::Char('y'))),
        vec![Effect::CancelDownload {
            job_id: paused_job.id,
            discard: true,
        }]
    );

    assert_eq!(
        reduce(&mut state, press(KeyCode::Char('C'))),
        vec![Effect::ClearCompletedDownloads]
    );
}

#[test]
fn quit_confirm_pause_all_emits_pause_all_and_quit() {
    let (mut state, _, ts) = seeded_state(true);
    state
        .downloads
        .jobs
        .push(sample_job(99, DownloadStatus::Downloading, ts));
    assert_eq!(reduce(&mut state, press(KeyCode::Char('q'))), []);
    assert!(matches!(state.modal, Some(ModalState::QuitConfirm)));
    assert_eq!(
        reduce(&mut state, press(KeyCode::Char('p'))),
        vec![Effect::PauseAllAndQuit]
    );
    assert!(state.should_quit);
}

#[test]
fn download_paused_event_updates_status_and_bytes() {
    let (mut state, _, ts) = seeded_state(true);
    let job = sample_job(55, DownloadStatus::Downloading, ts);
    let job_id = job.id;
    state.downloads.jobs = vec![job];
    let _ = reduce(
        &mut state,
        Action::DownloadEvent(DownloadEvent::Paused {
            job_id,
            downloaded_bytes: 312_000_000,
            total_bytes: Some(580_000_000),
            resumable: true,
        }),
    );
    assert_eq!(state.downloads.jobs[0].status, DownloadStatus::Paused);
    assert_eq!(state.downloads.jobs[0].downloaded_bytes, 312_000_000);
    assert_eq!(state.downloads.jobs[0].total_bytes, Some(580_000_000));
    assert!(!state.downloads.live_progress.contains_key(&job_id));
}

#[test]
fn download_progress_updates_chunks_and_completion_clears_live_progress() {
    let (mut state, _, ts) = seeded_state(true);
    let job = sample_job(20, DownloadStatus::Downloading, ts);
    let job_id = job.id;
    state.downloads.jobs = vec![job];

    let _ = reduce(
        &mut state,
        Action::DownloadEvent(DownloadEvent::Progress(DownloadProgress {
            job_id,
            bytes_downloaded: 1024,
            total_bytes: Some(4096),
            segments_completed: None,
            segments_total: None,
            active_connections: 4,
            target_connections: 8,
            chunks_completed: 2,
            chunks_total: Some(8),
            chunk_states: vec![
                ChunkVisualState::Done,
                ChunkVisualState::Active,
                ChunkVisualState::Retrying,
                ChunkVisualState::Pending,
            ],
            speed_bytes_per_sec: 14_800_000,
            eta_secs: Some(18),
            throttle_notice: Some("429: stepped down 8 -> 4 conns".to_owned()),
        })),
    );
    assert_eq!(
        state
            .downloads
            .live_progress
            .get(&job_id)
            .expect("live progress")
            .chunk_states
            .len(),
        4
    );

    let _ = reduce(
        &mut state,
        Action::DownloadEvent(DownloadEvent::Completed {
            job_id,
            output_path: PathBuf::from("D:/Downloads/Shaque S01E01.mp4"),
            duration_secs: 2520.0,
            verified_existing: false,
        }),
    );
    assert!(!state.downloads.live_progress.contains_key(&job_id));
    assert_eq!(state.downloads.jobs[0].status, DownloadStatus::Completed);
}

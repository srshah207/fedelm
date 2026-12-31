//! WHAT: TDD tests for Slice 6A contract fixes, poster bounds, resync, and polish helpers.
//! WHY:  Verifies edit-without-MAC preservation, saved-provider testing, and bounded poster cache.
//! FLOW: `AppState` / `PosterCache` -> Actions / inserts -> Asserted effects and bounds.

use app_domain::device_profile::{DeviceIdentitySummary, DeviceProfile};
use app_domain::provider::{ProviderProfile, SecretBackend, TestStatus};
use app_domain::value_objects::{MediaUrl, PortalUrl, QualityHeight};
use app_domain::vod::Season;
use app_tui::action::{Action, Effect, PendingDraftEffect};
use app_tui::components::series_tree::format_season_label;
use app_tui::poster_cache::{
    decode_poster_bounded, PosterCache, MAX_CACHED_POSTERS, MAX_POSTER_BYTES,
};
use app_tui::reducer::reduce;
use app_tui::state::{ActiveTab, AppState, ModalState, ProviderFormState};
use app_tui::theme::ThemeMode;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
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
        last_test_latency_ms: Some(42),
        last_test_message: Some("Connected in 42ms".to_owned()),
        last_tested_at: Some(ts),
        created_at: ts,
        updated_at: ts,
    }
}

#[test]
fn edit_provider_without_mac_queues_update_patch_not_create() {
    let mut state = AppState::new(ThemeMode::Dark);
    let id = Uuid::new_v4();
    let provider = sample_provider(id, "Home");
    state.providers = vec![provider.clone()];
    state.active_tab = ActiveTab::Providers;

    let mut form = ProviderFormState::for_edit(&provider);
    form.name_input.delete_line_by_head();
    form.name_input.insert_str("Renamed Home");
    state.modal = Some(ModalState::ProviderForm(Box::new(form)));

    let effects = reduce(&mut state, press(KeyCode::Char('s'), KeyModifiers::CONTROL));
    assert!(effects
        .iter()
        .any(|e| matches!(e, Effect::SaveProvider { edit_id: Some(eid), .. } if *eid == id)));
    let pending = state
        .pending_drafts
        .pop_front()
        .expect("pending update queued");
    match pending {
        PendingDraftEffect::Update(pid, patch) => {
            assert_eq!(pid, id);
            assert_eq!(patch.name.as_deref(), Some("Renamed Home"));
        }
        other => panic!("expected PendingDraftEffect::Update, got {other:?}"),
    }
}

#[test]
fn test_saved_provider_from_tab_queues_test_saved_without_draft() {
    let mut state = AppState::new(ThemeMode::Dark);
    let id = Uuid::new_v4();
    state.providers = vec![sample_provider(id, "Living Room")];
    state.active_provider_id = Some(id);
    state.active_tab = ActiveTab::Providers;

    let effects = reduce(&mut state, press(KeyCode::Char('t'), KeyModifiers::NONE));
    assert!(effects.contains(&Effect::StartTestConnection {
        provider_id: Some(id)
    }));
    let pending = state
        .pending_drafts
        .pop_front()
        .expect("pending test queued");
    match pending {
        PendingDraftEffect::TestSaved {
            provider_id,
            patch_override,
        } => {
            assert_eq!(provider_id, id);
            assert!(patch_override.is_none());
        }
        other => panic!("expected TestSaved, got {other:?}"),
    }
}

#[test]
fn download_stream_lagged_triggers_history_resync() {
    let mut state = AppState::new(ThemeMode::Dark);
    let effects = reduce(&mut state, Action::DownloadStreamLagged(12));
    assert!(effects.contains(&Effect::LoadDownloads));
}

#[test]
fn season_label_deduplicates_identical_name_and_number() {
    let dup = Season {
        id: "s1".to_owned(),
        video_id: "v1".to_owned(),
        name: "Season 1".to_owned(),
        number: 1,
    };
    assert_eq!(format_season_label(&dup), "Season 1");

    let empty = Season {
        id: "s2".to_owned(),
        video_id: "v1".to_owned(),
        name: "   ".to_owned(),
        number: 2,
    };
    assert_eq!(format_season_label(&empty), "Season 2");

    let named = Season {
        id: "s3".to_owned(),
        video_id: "v1".to_owned(),
        name: "Reckoning".to_owned(),
        number: 3,
    };
    assert_eq!(format_season_label(&named), "Season 3 — Reckoning");
}

#[test]
fn poster_cache_evicts_oldest_beyond_24_and_rejects_oversized_bytes() {
    let oversized = vec![0u8; MAX_POSTER_BYTES + 1];
    assert!(decode_poster_bounded(&oversized).is_err());

    let mut cache = PosterCache::halfblocks_for_test();
    for i in 0..=(MAX_CACHED_POSTERS + 2) {
        let url = MediaUrl::parse(&format!("https://cdn.example.test/p/{i}.png")).expect("url");
        let img = image::DynamicImage::new_rgb8(2, 2);
        cache.insert_decoded(&url, img);
    }
    assert_eq!(cache.cached_len(), MAX_CACHED_POSTERS);
    let evicted = MediaUrl::parse("https://cdn.example.test/p/0.png").expect("url");
    let newest = MediaUrl::parse(&format!(
        "https://cdn.example.test/p/{}.png",
        MAX_CACHED_POSTERS + 2
    ))
    .expect("url");
    assert!(cache.get_mut(&evicted).is_none());
    assert!(cache.get_mut(&newest).is_some());
}

#[test]
fn poster_loaded_consumes_pre_decoded_image_without_redecoding() {
    let mut state = AppState::new(ThemeMode::Dark);
    state.poster_cache = PosterCache::halfblocks_for_test();
    let url = MediaUrl::parse("https://cdn.example.test/decoded.png").expect("url");
    let decoded = app_tui::poster_cache::DecodedPoster::new(image::DynamicImage::new_rgb8(4, 4));
    assert!(format!("{decoded:?}").contains("4x4"));
    let _ = reduce(
        &mut state,
        Action::PosterLoaded {
            url: url.clone(),
            result: Ok(decoded),
        },
    );
    assert_eq!(state.poster_cache.cached_len(), 1);
    assert!(state.poster_cache.contains(&url));
}

#[test]
fn ffmpeg_install_hint_is_os_parameterized() {
    use app_domain::download::FfmpegCapabilities;

    assert_eq!(
        FfmpegCapabilities::install_hint_for_os("macos"),
        "brew install ffmpeg"
    );
    assert_eq!(
        FfmpegCapabilities::install_hint_for_os("windows"),
        "winget install Gyan.FFmpeg"
    );
    assert_eq!(
        FfmpegCapabilities::install_hint_for_os("linux"),
        "sudo apt install ffmpeg"
    );
}

#[test]
fn poster_loaded_error_marks_failed_and_renders_no_poster() {
    use app_domain::error::DomainError;
    use app_domain::vod::{VodItem, VodKind};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    let mut state = AppState::new(ThemeMode::Dark);
    state.poster_cache = PosterCache::halfblocks_for_test();
    let url = MediaUrl::parse("https://cdn.example.test/missing.jpg").expect("url");
    state.library.items = vec![VodItem {
        id: "1".to_owned(),
        name: "Poster Test".to_owned(),
        kind: VodKind::Movie,
        year: Some(2024),
        rating: Some(7.5),
        genres: vec![],
        director: None,
        actors: vec![],
        description: None,
        poster_url: Some(url.clone()),
        added_at: None,
        cmd: None,
        legacy_series_episodes: vec![],
        imdb_id: None,
        tmdb_id: None,
    }];

    let _ = reduce(
        &mut state,
        Action::PosterLoaded {
            url: url.clone(),
            result: Err(DomainError::Network("poster HTTP 404".to_owned())),
        },
    );
    assert!(state.poster_cache.is_failed(&url));

    let mut term = Terminal::new(TestBackend::new(120, 32)).expect("term");
    term.draw(|f| app_tui::components::render(f, &mut state))
        .expect("draw");
    let screen: String = term
        .backend()
        .buffer()
        .content()
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect();
    assert!(!screen.contains("Loading poster..."));
    assert!(screen.contains("[ No Poster ]"));
}

#[test]
fn press_p_on_movie_emits_play_vod_and_modal_uses_selected_season() {
    use app_domain::vod::{Episode, VodItem, VodKind};
    use app_tui::state::SeriesDrillDown;

    let mut state = AppState::new(ThemeMode::Dark);
    let pid = Uuid::new_v4();
    state.providers = vec![sample_provider(pid, "Home")];
    state.active_provider_id = Some(pid);

    let movie = VodItem {
        id: "m1".to_owned(),
        name: "Sample Movie".to_owned(),
        kind: VodKind::Movie,
        year: Some(2025),
        rating: Some(8.0),
        genres: vec![],
        director: None,
        actors: vec![],
        description: None,
        poster_url: None,
        added_at: None,
        cmd: Some("/media/m1.mpg".to_owned()),
        legacy_series_episodes: vec![],
        imdb_id: None,
        tmdb_id: None,
    };
    state.library.items = vec![movie.clone()];
    let effects = reduce(&mut state, press(KeyCode::Char('p'), KeyModifiers::NONE));
    assert!(effects
        .iter()
        .any(|e| matches!(e, Effect::PlayVod { vod, episode: None, .. } if vod.id == "m1")));

    // Multi-season selection: selecting Season 2 must prefill Season 2 (not Season 1).
    let mut series = movie;
    series.id = "s99".to_owned();
    series.kind = VodKind::Series;
    let mut drill = SeriesDrillDown::new(series);
    let s1 = Season {
        id: "sec1".to_owned(),
        video_id: "s99".to_owned(),
        name: "Season 1".to_owned(),
        number: 1,
    };
    let s2 = Season {
        id: "sec2".to_owned(),
        video_id: "s99".to_owned(),
        name: "Season 2".to_owned(),
        number: 2,
    };
    drill.seasons = vec![s1, s2];
    drill.episodes_by_season.insert(
        "sec2".to_owned(),
        vec![Episode {
            id: "ep201".to_owned(),
            video_id: "s99".to_owned(),
            season_id: "sec2".to_owned(),
            number: 1,
            name: "S2 Premiere".to_owned(),
            cmd: "/ep201".to_owned(),
            protocol: "http".to_owned(),
        }],
    );
    drill.tree_state.select(vec!["s:sec2".to_owned()]);
    state.library.drill_down = Some(drill);

    let _ = reduce(&mut state, press(KeyCode::Char('d'), KeyModifiers::NONE));
    match &state.modal {
        Some(ModalState::DownloadOptions(opts)) => {
            assert_eq!(opts.season_number, Some(2));
            assert_eq!(opts.candidates.len(), 1);
            assert_eq!(opts.candidates[0].season_number, 2);
        }
        other => panic!("expected DownloadOptions modal, got {other:?}"),
    }
}

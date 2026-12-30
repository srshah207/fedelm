//! WHAT: Pure TEA reducer tests for navigation, Spotlight `Ctrl+K`, theme, toasts, and quit guard.
//! WHY:  Verifies all state transitions deterministically without spawning a terminal or runtime.
//! FLOW: `AppState` + `Action` -> `reduce()` -> asserted state changes and emitted `Effect`s.

use app_domain::download::{DownloadJobRecord, DownloadStatus};
use app_domain::value_objects::QualityHeight;
use app_tui::action::{Action, Effect};
use app_tui::reducer::reduce;
use app_tui::state::{ActiveTab, AppState, FocusPane, ModalState, ToastLevel};
use app_tui::theme::ThemeMode;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
use jiff::Timestamp;
use std::path::PathBuf;
use uuid::Uuid;

fn press(code: KeyCode, modifiers: KeyModifiers) -> Action {
    Action::Key(KeyEvent {
        code,
        modifiers,
        kind: KeyEventKind::Press,
        state: KeyEventState::NONE,
    })
}

#[test]
fn tab_switching_and_focus_cycling_wrap_cleanly() {
    let mut state = AppState::new(ThemeMode::Dark);
    assert_eq!(state.active_tab, ActiveTab::Library);
    assert_eq!(state.focus, FocusPane::Main);

    let _ = reduce(&mut state, press(KeyCode::Char('2'), KeyModifiers::NONE));
    assert_eq!(state.active_tab, ActiveTab::Downloads);

    let _ = reduce(&mut state, press(KeyCode::Char('3'), KeyModifiers::NONE));
    assert_eq!(state.active_tab, ActiveTab::Providers);

    let _ = reduce(&mut state, press(KeyCode::Char('1'), KeyModifiers::NONE));
    assert_eq!(state.active_tab, ActiveTab::Library);

    state.inspector_open = true;
    state.breakpoint = app_tui::layout::Breakpoint::Wide;
    state.focus = FocusPane::Sidebar;
    let _ = reduce(&mut state, press(KeyCode::Tab, KeyModifiers::NONE));
    assert_eq!(state.focus, FocusPane::Main);
    let _ = reduce(&mut state, press(KeyCode::Tab, KeyModifiers::NONE));
    assert_eq!(state.focus, FocusPane::Inspector);
    let _ = reduce(&mut state, press(KeyCode::Tab, KeyModifiers::NONE));
    assert_eq!(state.focus, FocusPane::Sidebar);
    let _ = reduce(&mut state, press(KeyCode::BackTab, KeyModifiers::SHIFT));
    assert_eq!(state.focus, FocusPane::Inspector);
}

#[test]
fn theme_toggle_flips_dark_and_light() {
    let mut state = AppState::new(ThemeMode::Dark);
    let _ = reduce(&mut state, press(KeyCode::Char('t'), KeyModifiers::ALT));
    assert_eq!(state.theme.mode, ThemeMode::Light);
    let _ = reduce(&mut state, press(KeyCode::Char('t'), KeyModifiers::ALT));
    assert_eq!(state.theme.mode, ThemeMode::Dark);
}

#[test]
fn spotlight_opens_filters_fuzzy_and_executes_command() {
    let mut state = AppState::new(ThemeMode::Dark);
    let _ = reduce(&mut state, press(KeyCode::Char('k'), KeyModifiers::CONTROL));
    assert!(matches!(state.modal, Some(ModalState::Spotlight(_))));

    for ch in "theme".chars() {
        let _ = reduce(&mut state, press(KeyCode::Char(ch), KeyModifiers::NONE));
    }

    if let Some(ModalState::Spotlight(spot)) = &state.modal {
        assert_ne!(spot.filtered, []);
        assert!(spot.filtered[0].command.title.contains("Theme"));
    } else {
        panic!("expected Spotlight modal");
    }

    let _ = reduce(&mut state, press(KeyCode::Enter, KeyModifiers::NONE));
    assert!(state.modal.is_none());
    assert_eq!(state.theme.mode, ThemeMode::Light);
}

#[test]
fn toasts_cap_and_expire_on_ticks() {
    let mut state = AppState::new(ThemeMode::Dark);
    state.push_toast(ToastLevel::Info, "One");
    state.push_toast(ToastLevel::Success, "Two");
    state.push_toast(ToastLevel::Warning, "Three");
    state.push_toast(ToastLevel::Danger, "Four");
    assert_eq!(state.toasts.len(), 3);
    assert_eq!(state.toasts[0].message, "Two");

    for _ in 0..80 {
        let _ = reduce(&mut state, Action::Tick);
    }
    assert_eq!(state.toasts, []);
}

#[test]
fn quit_confirms_when_downloads_are_active_and_second_ctrl_c_exits() {
    let mut state = AppState::new(ThemeMode::Dark);
    let now = Timestamp::now();
    state.downloads.jobs.push(DownloadJobRecord {
        id: Uuid::new_v4(),
        provider_id: Uuid::new_v4(),
        vod_id: "1".to_owned(),
        title: "Sample Series".to_owned(),
        season_number: Some(1),
        episode_number: Some(1),
        language: None,
        quality: QualityHeight::new(1080).unwrap(),
        container: app_domain::subtitle::OutputContainer::Mp4,
        output_path: PathBuf::from("sample.mp4"),
        duration_secs: None,
        status: DownloadStatus::Downloading,
        error_message: None,
        subtitle_summary: None,
        subtitle_warning: None,
        resume_spec: None,
        downloaded_bytes: 0,
        total_bytes: None,
        resumable: true,
        part_dir_name: None,
        paused_at: None,
        created_at: now,
        updated_at: now,
    });

    let effects = reduce(&mut state, press(KeyCode::Char('q'), KeyModifiers::NONE));
    assert_eq!(effects, []);
    assert!(matches!(state.modal, Some(ModalState::QuitConfirm)));
    assert!(!state.should_quit);

    let effects = reduce(&mut state, press(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(state.should_quit);
    assert!(effects.contains(&Effect::Quit));
}

#[test]
fn release_key_events_are_ignored_by_reducer() {
    let mut state = AppState::new(ThemeMode::Dark);
    let released = Action::Key(KeyEvent {
        code: KeyCode::Char('2'),
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Release,
        state: KeyEventState::NONE,
    });
    let _ = reduce(&mut state, released);
    assert_eq!(state.active_tab, ActiveTab::Library);
}

//! WHAT: Unit tests for crossterm key filtering and backend-agnostic `TextArea` input translation.
//! WHY:  Guards against the Windows `ConPTY` double-keypress bug (`KeyEventKind::Release`).
//! FLOW: Synthetic `crossterm::event::KeyEvent` -> `translate_key_event` / `crossterm_to_textarea_input`.

use app_tui::input_adapter::{crossterm_to_textarea_input, translate_key_event};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
use ratatui_textarea::Key;

fn key(code: KeyCode, modifiers: KeyModifiers, kind: KeyEventKind) -> KeyEvent {
    KeyEvent {
        code,
        modifiers,
        kind,
        state: KeyEventState::NONE,
    }
}

#[test]
fn release_key_events_are_dropped_for_windows_conpty() {
    let released = key(
        KeyCode::Char('a'),
        KeyModifiers::NONE,
        KeyEventKind::Release,
    );
    assert_eq!(translate_key_event(released), None);
}

#[test]
fn press_and_repeat_key_events_are_preserved() {
    let pressed = key(
        KeyCode::Char('k'),
        KeyModifiers::CONTROL,
        KeyEventKind::Press,
    );
    let repeated = key(KeyCode::Down, KeyModifiers::NONE, KeyEventKind::Repeat);
    assert_eq!(translate_key_event(pressed), Some(pressed));
    assert_eq!(translate_key_event(repeated), Some(repeated));
}

#[test]
fn maps_chars_navigation_and_modifiers_to_textarea_input() {
    let ch = key(
        KeyCode::Char('x'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        KeyEventKind::Press,
    );
    let mapped = crossterm_to_textarea_input(ch);
    assert_eq!(mapped.key, Key::Char('x'));
    assert!(mapped.ctrl);
    assert!(mapped.shift);
    assert!(!mapped.alt);

    let bs = crossterm_to_textarea_input(key(
        KeyCode::Backspace,
        KeyModifiers::NONE,
        KeyEventKind::Press,
    ));
    assert_eq!(bs.key, Key::Backspace);

    let f5 =
        crossterm_to_textarea_input(key(KeyCode::F(5), KeyModifiers::ALT, KeyEventKind::Press));
    assert_eq!(f5.key, Key::F(5));
    assert!(f5.alt);

    let esc =
        crossterm_to_textarea_input(key(KeyCode::Esc, KeyModifiers::NONE, KeyEventKind::Press));
    assert_eq!(esc.key, Key::Esc);
}

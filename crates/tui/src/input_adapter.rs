//! WHAT: Pure adapter filtering Windows release events and translating keys to `ratatui_textarea`.
//! WHY:  Fixes Windows `ConPTY` double-keypresses and avoids pulling a duplicate `crossterm` crate.
//! FLOW: `crossterm::event::KeyEvent` -> Drop `Release` -> Backend-agnostic `Input`.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui_textarea::{Input, Key};

/// Filters out `KeyEventKind::Release` so Windows `ConPTY` never double-fires keys.
#[must_use]
pub const fn translate_key_event(event: KeyEvent) -> Option<KeyEvent> {
    match event.kind {
        KeyEventKind::Press | KeyEventKind::Repeat => Some(event),
        KeyEventKind::Release => None,
    }
}

/// Converts a `crossterm` key event into `ratatui_textarea`'s backend-agnostic `Input`.
#[must_use]
pub const fn crossterm_to_textarea_input(event: KeyEvent) -> Input {
    let key = match event.code {
        KeyCode::Char(c) => Key::Char(c),
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Enter => Key::Enter,
        KeyCode::Left => Key::Left,
        KeyCode::Right => Key::Right,
        KeyCode::Up => Key::Up,
        KeyCode::Down => Key::Down,
        KeyCode::Tab | KeyCode::BackTab => Key::Tab,
        KeyCode::Delete => Key::Delete,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        KeyCode::PageUp => Key::PageUp,
        KeyCode::PageDown => Key::PageDown,
        KeyCode::Esc => Key::Esc,
        KeyCode::F(n) => Key::F(n),
        _ => Key::Null,
    };

    Input {
        key,
        ctrl: event.modifiers.contains(KeyModifiers::CONTROL),
        alt: event.modifiers.contains(KeyModifiers::ALT),
        shift: event.modifiers.contains(KeyModifiers::SHIFT)
            || matches!(event.code, KeyCode::BackTab),
    }
}

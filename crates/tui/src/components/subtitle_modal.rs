//! WHAT: Floating `SubtitleSettingsModal` sheet for `OpenSubtitles` credentials and container prefs.
//! WHY:  Keeps API keys masked in UI while showing live key-test status and remaining daily quota.
//! FLOW: `SubtitleSettingsFormState` -> Aligned rows + quota pill + test/save action footer.

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::components::{centered_rect, render_sheet_block};
use crate::layout_map::HitTarget;
use crate::state::{text_val, AppState};
use crate::subtitle_form::{SubtitleFormField, SubtitleSettingsFormState};

const LABEL_WIDTH: u16 = 26;

pub fn render(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &mut AppState,
    form: &SubtitleSettingsFormState,
) {
    let theme = state.theme;
    let rect = centered_rect(area, 80, 20);
    let inner = render_sheet_block(
        frame,
        rect,
        Span::styled(
            " Subtitle & OpenSubtitles Settings ",
            Style::new()
                .fg(theme.text_primary)
                .add_modifier(Modifier::BOLD),
        ),
        theme,
    );

    let [status_area, sep_area, fields_area, note_area, footer_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(10),
        Constraint::Length(2),
        Constraint::Length(1),
    ])
    .areas(inner);

    render_status_bar(frame, status_area, theme, form);
    frame.render_widget(
        Paragraph::new("─".repeat(usize::from(sep_area.width)))
            .style(Style::new().fg(theme.border_unfocused)),
        sep_area,
    );

    for (idx, field) in SubtitleFormField::ALL.into_iter().enumerate() {
        let y = fields_area
            .y
            .saturating_add(u16::try_from(idx).unwrap_or(0));
        if y >= fields_area.bottom() {
            break;
        }
        render_row(
            frame,
            Rect::new(fields_area.x, y, fields_area.width, 1),
            state,
            form,
            field,
        );
    }

    render_notes(frame, note_area, state, form);
    render_footer(frame, footer_area, state);
}

fn render_status_bar(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: crate::theme::Theme,
    form: &SubtitleSettingsFormState,
) {
    let mut spans = vec![Span::styled(
        " OpenSubtitles REST v1 ",
        Style::new().fg(theme.accent).add_modifier(Modifier::BOLD),
    )];
    if let Some(pill) = form.quota_pill() {
        spans.push(Span::styled(
            format!(" · {pill}"),
            Style::new().fg(theme.success).add_modifier(Modifier::BOLD),
        ));
    }
    if form.testing {
        spans.push(Span::styled(
            " · Testing key…",
            Style::new().fg(theme.warning),
        ));
    } else if let Some(msg) = &form.test_status {
        spans.push(Span::styled(
            format!(" · {msg}"),
            Style::new().fg(theme.text_secondary),
        ));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_row(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &AppState,
    form: &SubtitleSettingsFormState,
    field: SubtitleFormField,
) {
    let theme = state.theme;
    let active = form.focused_field == field;
    let [label_area, val_area] =
        Layout::horizontal([Constraint::Length(LABEL_WIDTH), Constraint::Min(16)]).areas(area);
    let label_style = if active {
        Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(theme.text_secondary)
    };
    let label = match field {
        SubtitleFormField::OpenSubtitlesEnabled => " OpenSubtitles Enabled",
        SubtitleFormField::ApiKey => " API Key (Vault)",
        SubtitleFormField::Username => " Username (opt)",
        SubtitleFormField::Password => " Password (opt)",
        SubtitleFormField::DefaultContainer => " Default Container",
        SubtitleFormField::Policy => " Subtitle Policy",
        SubtitleFormField::PreferredLanguages => " Preferred Languages",
        SubtitleFormField::DefaultTrackOn => " Default Track On",
        SubtitleFormField::ExcludeMachineTranslated => " Exclude Machine/AI",
        SubtitleFormField::ExcludeHearingImpaired => " Exclude Hearing-Imp.",
    };
    frame.render_widget(Paragraph::new(label).style(label_style), label_area);

    let bg = if active {
        theme.surface_subtle
    } else {
        theme.sheet_bg
    };
    let style = Style::new().fg(theme.text_primary).bg(bg);
    match field {
        SubtitleFormField::OpenSubtitlesEnabled => {
            draw_toggle(frame, val_area, form.opensubtitles_enabled, style);
        }
        SubtitleFormField::DefaultTrackOn => {
            draw_toggle(frame, val_area, form.default_track_on, style);
        }
        SubtitleFormField::ExcludeMachineTranslated => {
            draw_toggle(frame, val_area, form.exclude_machine_translated, style);
        }
        SubtitleFormField::ExcludeHearingImpaired => {
            draw_toggle(frame, val_area, form.exclude_hearing_impaired, style);
        }
        SubtitleFormField::DefaultContainer => {
            frame.render_widget(
                Paragraph::new(format!("{} (←/→)", form.default_container.label())).style(style),
                val_area,
            );
        }
        SubtitleFormField::Policy => {
            frame.render_widget(
                Paragraph::new(format!("{} (←/→)", form.policy.label())).style(style),
                val_area,
            );
        }
        SubtitleFormField::ApiKey => draw_secret(
            frame,
            val_area,
            &form.api_key_input,
            form.has_saved_api_key,
            form.clear_api_key,
            form.reveal_api_key,
            "Paste OpenSubtitles API key",
            style,
            theme.text_muted,
        ),
        SubtitleFormField::Password => draw_secret(
            frame,
            val_area,
            &form.password_input,
            form.has_saved_password,
            form.clear_password,
            form.reveal_password,
            "Optional password",
            style,
            theme.text_muted,
        ),
        SubtitleFormField::Username => {
            draw_text(
                frame,
                val_area,
                &form.username_input,
                "Optional username",
                active,
                style,
                theme.text_muted,
            );
        }
        SubtitleFormField::PreferredLanguages => {
            draw_text(
                frame,
                val_area,
                &form.languages_input,
                "eng, hin",
                active,
                style,
                theme.text_muted,
            );
        }
    }
}

fn draw_toggle(frame: &mut Frame<'_>, area: Rect, on: bool, style: Style) {
    let text = if on {
        "[✓] Enabled (Space)"
    } else {
        "[ ] Off (Space)"
    };
    frame.render_widget(Paragraph::new(text).style(style), area);
}

fn draw_text(
    frame: &mut Frame<'_>,
    area: Rect,
    input: &ratatui_textarea::TextArea<'static>,
    placeholder: &str,
    active: bool,
    style: Style,
    muted: Color,
) {
    if !active && input.is_empty() {
        frame.render_widget(
            Paragraph::new(placeholder)
                .style(Style::new().fg(muted).bg(style.bg.unwrap_or(Color::Reset))),
            area,
        );
        return;
    }
    let mut widget = input.clone();
    widget.set_style(style);
    widget.set_cursor_line_style(style);
    widget.set_placeholder_style(Style::new().fg(muted));
    frame.render_widget(&widget, area);
}

#[allow(clippy::too_many_arguments)]
fn draw_secret(
    frame: &mut Frame<'_>,
    area: Rect,
    input: &ratatui_textarea::TextArea<'static>,
    has_saved: bool,
    will_clear: bool,
    reveal: bool,
    empty_hint: &str,
    style: Style,
    muted: Color,
) {
    let raw = text_val(input);
    let shown = if will_clear {
        "[Will Clear on Save]".to_owned()
    } else if raw.is_empty() && has_saved {
        "[Saved — leave blank to keep]".to_owned()
    } else if raw.is_empty() {
        empty_hint.to_owned()
    } else if reveal {
        raw.to_owned()
    } else {
        "●".repeat(raw.chars().count())
    };
    let fg = if raw.is_empty() && !will_clear {
        muted
    } else {
        style.fg.unwrap_or(Color::White)
    };
    frame.render_widget(
        Paragraph::new(shown).style(Style::new().fg(fg).bg(style.bg.unwrap_or(Color::Reset))),
        area,
    );
}

fn render_notes(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &AppState,
    form: &SubtitleSettingsFormState,
) {
    let theme = state.theme;
    let line = if let Some(err) = &form.validation_error {
        Line::from(Span::styled(
            format!(" ✗ {err}"),
            Style::new().fg(theme.danger),
        ))
    } else {
        Line::from(Span::styled(
            " VLC-toggleable soft tracks (disposition=0 by default). Keys stay in OS Vault.",
            Style::new().fg(theme.text_muted),
        ))
    };
    frame.render_widget(Paragraph::new(line), area);
}

fn render_footer(frame: &mut Frame<'_>, area: Rect, state: &mut AppState) {
    let theme = state.theme;
    frame.render_widget(
        Paragraph::new(" Tab Field · ^R Reveal · ^X Clear · ^T Test Key · ^S Save · Esc Cancel")
            .style(Style::new().fg(theme.text_muted)),
        area,
    );
    let label = " Save ";
    let w = u16::try_from(label.chars().count()).unwrap_or(6);
    if area.width > w.saturating_add(4) {
        let btn = Rect::new(
            area.right().saturating_sub(w.saturating_add(1)),
            area.y,
            w,
            1,
        );
        frame.render_widget(Paragraph::new(label).style(theme.pill_style(true)), btn);
        state
            .layout_map
            .register_click(btn, HitTarget::ModalConfirm);
    }
}

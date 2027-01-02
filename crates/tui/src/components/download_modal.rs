//! WHAT: Floating `DownloadOptionsModal` sheet with `FFmpeg` check and live range validation.
//! WHY:  Confirms language, quality, range, concurrency, and destination before queueing IO.
//! FLOW: `DownloadOptionsState` -> Header + aligned rows + amber/red notes + action footer.

use app_domain::download::FfmpegCapabilities;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::components::{centered_rect, render_sheet_block};
use crate::download_options::{DownloadOptionField, DownloadOptionsState};
use crate::layout_map::HitTarget;
use crate::state::AppState;

const LABEL_WIDTH: u16 = 22;

pub fn render(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &mut AppState,
    opts: &DownloadOptionsState,
) {
    let theme = state.theme;
    let rect = centered_rect(area, 76, 17);
    let inner = render_sheet_block(
        frame,
        rect,
        Span::styled(
            " Download Options ",
            Style::new()
                .fg(theme.text_primary)
                .add_modifier(Modifier::BOLD),
        ),
        theme,
    );

    let [header_area, sep_area, fields_area, note_area, footer_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(6),
        Constraint::Length(3),
        Constraint::Length(1),
    ])
    .areas(inner);

    frame.render_widget(
        Paragraph::new(Span::styled(
            format!(" {}", opts.header_summary()),
            Style::new().fg(theme.accent).add_modifier(Modifier::BOLD),
        )),
        header_area,
    );
    frame.render_widget(
        Paragraph::new("─".repeat(usize::from(sep_area.width)))
            .style(Style::new().fg(theme.border_unfocused)),
        sep_area,
    );

    let mut row_idx = 0_u16;
    for &field in opts.visible_fields() {
        if matches!(
            field,
            DownloadOptionField::SubtitlePolicy | DownloadOptionField::SubtitleLanguages
        ) {
            continue;
        }
        let y = fields_area.y.saturating_add(row_idx);
        if y >= fields_area.bottom() {
            break;
        }
        let row_rect = Rect::new(fields_area.x, y, fields_area.width, 1);
        if field == DownloadOptionField::Container {
            render_compact_subs_row(frame, row_rect, state, opts);
        } else {
            render_row(frame, row_rect, state, opts, field);
        }
        row_idx += 1;
    }

    let ffmpeg_ready = state
        .ffmpeg_caps
        .as_ref()
        .is_some_and(FfmpegCapabilities::is_ready);
    render_notes(frame, note_area, state, opts, ffmpeg_ready);
    render_footer(
        frame,
        footer_area,
        state,
        ffmpeg_ready && opts.validation_error.is_none(),
    );
}

fn render_row(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &AppState,
    opts: &DownloadOptionsState,
    field: DownloadOptionField,
) {
    let theme = state.theme;
    let active = opts.focused_field == field;
    let [label_area, val_area] =
        Layout::horizontal([Constraint::Length(LABEL_WIDTH), Constraint::Min(16)]).areas(area);
    let label_style = if active {
        Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(theme.text_secondary)
    };
    let label = match field {
        DownloadOptionField::Scope => " Scope",
        DownloadOptionField::Language => " Language Filter",
        DownloadOptionField::Quality => " Quality",
        DownloadOptionField::EpisodeRange => " Episode Range",
        DownloadOptionField::MaxConnections => " Max Connections",
        DownloadOptionField::Container
        | DownloadOptionField::SubtitlePolicy
        | DownloadOptionField::SubtitleLanguages => " Container / Subs",
        DownloadOptionField::OutputDir => " Output Directory",
    };
    frame.render_widget(Paragraph::new(label).style(label_style), label_area);

    let bg = if active {
        theme.surface_subtle
    } else {
        theme.sheet_bg
    };
    let style = Style::new().fg(theme.text_primary).bg(bg);
    match field {
        DownloadOptionField::Scope => {
            frame.render_widget(
                Paragraph::new(format!("{} (←/→)", opts.scope.label())).style(style),
                val_area,
            );
        }
        DownloadOptionField::Language => draw_input(
            frame,
            val_area,
            &opts.language_input,
            "Any / default audio",
            active,
            style,
            theme.text_muted,
        ),
        DownloadOptionField::EpisodeRange => draw_input(
            frame,
            val_area,
            &opts.episode_range_input,
            "e.g. 1-3,5",
            active,
            style,
            theme.text_muted,
        ),
        DownloadOptionField::OutputDir => draw_input(
            frame,
            val_area,
            &opts.output_dir_input,
            "./Downloads",
            active,
            style,
            theme.text_muted,
        ),
        DownloadOptionField::Quality => {
            frame.render_widget(
                Paragraph::new(format!("{}p (←/→)", opts.quality)).style(style),
                val_area,
            );
        }
        DownloadOptionField::MaxConnections => {
            frame.render_widget(
                Paragraph::new(format!(
                    "{} (←/→ · Lower if HTTP 429/458)",
                    opts.max_connections
                ))
                .style(style),
                val_area,
            );
        }
        DownloadOptionField::Container
        | DownloadOptionField::SubtitlePolicy
        | DownloadOptionField::SubtitleLanguages => {}
    }
}

fn render_compact_subs_row(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &AppState,
    opts: &DownloadOptionsState,
) {
    let theme = state.theme;
    let active_any = matches!(
        opts.focused_field,
        DownloadOptionField::Container
            | DownloadOptionField::SubtitlePolicy
            | DownloadOptionField::SubtitleLanguages
    );
    let [label_area, val_area] =
        Layout::horizontal([Constraint::Length(LABEL_WIDTH), Constraint::Min(24)]).areas(area);
    let label_style = if active_any {
        Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(theme.text_secondary)
    };
    frame.render_widget(
        Paragraph::new(" Container / Subs").style(label_style),
        label_area,
    );

    let [c_area, p_area, l_area] = Layout::horizontal([
        Constraint::Length(9),
        Constraint::Length(17),
        Constraint::Min(8),
    ])
    .areas(val_area);
    let cell_style = |f: DownloadOptionField| {
        if opts.focused_field == f {
            Style::new()
                .fg(theme.text_primary)
                .bg(theme.surface_subtle)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(theme.text_primary).bg(theme.sheet_bg)
        }
    };
    let c_label = format!("[{}]", opts.container.as_str().to_ascii_uppercase());
    frame.render_widget(
        Paragraph::new(c_label).style(cell_style(DownloadOptionField::Container)),
        c_area,
    );
    let p_label = format!("Subs:{}", opts.subtitle_policy.as_str());
    frame.render_widget(
        Paragraph::new(p_label).style(cell_style(DownloadOptionField::SubtitlePolicy)),
        p_area,
    );
    draw_input(
        frame,
        l_area,
        &opts.sub_languages_input,
        "eng,hin",
        opts.focused_field == DownloadOptionField::SubtitleLanguages,
        cell_style(DownloadOptionField::SubtitleLanguages),
        theme.text_muted,
    );
}

fn render_notes(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &AppState,
    opts: &DownloadOptionsState,
    ffmpeg_ready: bool,
) {
    let theme = state.theme;
    let mut lines = Vec::new();
    if !ffmpeg_ready {
        lines.push(Line::from(Span::styled(
            format!(
                " ▲ FFmpeg missing · Install: {}",
                FfmpegCapabilities::install_hint_for_os(state.os_hint)
            ),
            Style::new().fg(theme.warning).add_modifier(Modifier::BOLD),
        )));
    }
    if let Some(err) = &opts.validation_error {
        lines.push(Line::from(Span::styled(
            format!(" ✗ {err}"),
            Style::new().fg(theme.danger),
        )));
    }
    frame.render_widget(Paragraph::new(lines), area);
}

fn render_footer(frame: &mut Frame<'_>, area: Rect, state: &mut AppState, can_queue: bool) {
    let theme = state.theme;
    frame.render_widget(
        Paragraph::new(" Tab Field · Ctrl+S Queue · Esc Cancel")
            .style(Style::new().fg(theme.text_muted)),
        area,
    );
    let label = " Queue Download ";
    let w = u16::try_from(label.chars().count()).unwrap_or(16);
    if area.width > w.saturating_add(4) {
        let btn = Rect::new(
            area.right().saturating_sub(w.saturating_add(1)),
            area.y,
            w,
            1,
        );
        let style = if can_queue {
            theme.pill_style(true)
        } else {
            Style::new().fg(theme.text_muted).bg(theme.surface_subtle)
        };
        frame.render_widget(Paragraph::new(label).style(style), btn);
        if can_queue {
            state
                .layout_map
                .register_click(btn, HitTarget::ModalConfirm);
        }
    }
}

fn draw_input(
    frame: &mut Frame<'_>,
    area: Rect,
    input: &ratatui_textarea::TextArea<'static>,
    placeholder: &str,
    active: bool,
    style: Style,
    placeholder_fg: Color,
) {
    if !active && input.is_empty() {
        frame.render_widget(
            Paragraph::new(placeholder).style(
                Style::new()
                    .fg(placeholder_fg)
                    .bg(style.bg.unwrap_or(Color::Reset)),
            ),
            area,
        );
        return;
    }
    let mut widget = input.clone();
    widget.set_style(style);
    widget.set_cursor_line_style(style);
    widget.set_placeholder_style(Style::new().fg(placeholder_fg));
    frame.render_widget(&widget, area);
}

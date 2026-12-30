//! WHAT: Full-width Downloads tab with IDM multi-bar chunk visualizer and queue controls.
//! WHY:  Exposes per-chunk progress, AIMD throttling, failures, and completed paths cleanly.
//! FLOW: `DownloadsState` -> Summary/actions header + 3-line job cards -> `LayoutMap` clicks.

use app_domain::chunk_planner::{downsample_chunk_states, ChunkVisualState};
use app_domain::download::{DownloadJobRecord, DownloadProgress, DownloadStatus};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, LineGauge, Paragraph, Sparkline};
use ratatui::Frame;
use throbber_widgets_tui::{Throbber, WhichUse};

use crate::components::download_bar::{bytes_to_mb, progress_pct};
use crate::layout_map::{DownloadTabButton, HitTarget, ScrollTarget};
use crate::state::{AppState, FocusPane};
use crate::theme::{Theme, ThemeMode};

const CHUNK_SLOTS_WIDE: usize = 32;
const CHUNK_SLOTS_COMPACT: usize = 24;

pub fn render(frame: &mut Frame<'_>, area: Rect, state: &mut AppState) {
    let theme = state.theme;
    let focused = state.focus == FocusPane::Main;
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style(focused))
        .style(theme.base_style())
        .title(Span::styled(
            " Downloads ",
            Style::new()
                .fg(theme.text_primary)
                .add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height < 4 || inner.width < 24 {
        return;
    }

    let [header_area, sep_area, list_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
    ])
    .areas(inner);

    render_header(frame, header_area, state);
    frame.render_widget(
        Paragraph::new("─".repeat(usize::from(sep_area.width)))
            .style(Style::new().fg(theme.border_unfocused)),
        sep_area,
    );
    state
        .layout_map
        .register_scroll_zone(ScrollTarget::MainList, list_area);

    if state.downloads.jobs.is_empty() {
        frame.render_widget(
            Paragraph::new(" No downloads queued yet. Press d on a title in Library.")
                .style(Style::new().fg(theme.text_secondary)),
            list_area,
        );
        return;
    }

    let mut y = list_area.y;
    let jobs = state.downloads.jobs.clone();
    for (idx, job) in jobs.iter().enumerate() {
        let prog = state.downloads.live_progress.get(&job.id).cloned();
        let show_sparkline = prog.is_some() && list_area.width >= 60;
        let card_h: u16 = if show_sparkline { 6 } else { 3 };
        if y.saturating_add(card_h) > list_area.bottom() {
            break;
        }
        let card = Rect::new(list_area.x, y, list_area.width, card_h);
        let selected = idx == state.downloads.selected_job_idx;
        render_job_row(
            frame,
            card,
            state,
            job,
            prog.as_ref(),
            selected,
            focused,
            show_sparkline,
        );
        state
            .layout_map
            .register_click(card, HitTarget::DownloadTabRow(idx));
        y = y.saturating_add(card_h);
    }
}

fn render_header(frame: &mut Frame<'_>, area: Rect, state: &mut AppState) {
    let theme = state.theme;
    let active = state.downloads.active_count();
    let paused = state.downloads.paused_count();
    let queued = state.downloads.queued_count();
    let completed = state
        .downloads
        .jobs
        .iter()
        .filter(|j| j.status == DownloadStatus::Completed)
        .count();
    let failed = state
        .downloads
        .jobs
        .iter()
        .filter(|j| j.status == DownloadStatus::Failed)
        .count();
    let counts =
        format!(" Act {active} · Paused {paused} · Q {queued} · Done {completed} · Fail {failed}");
    let buttons = [
        (" Pause (p) ", DownloadTabButton::Pause),
        (" Resume (r) ", DownloadTabButton::Resume),
        (" Cancel (c) ", DownloadTabButton::Cancel),
        (" Discard (X) ", DownloadTabButton::Discard),
        (" Clear (C) ", DownloadTabButton::ClearCompleted),
    ];
    let total_w: u16 = buttons
        .iter()
        .map(|(l, _)| u16::try_from(l.chars().count()).unwrap_or(10) + 1)
        .sum();
    let count_w = area.width.saturating_sub(total_w);
    frame.render_widget(
        Paragraph::new(Span::styled(
            counts,
            Style::new()
                .fg(theme.text_secondary)
                .add_modifier(Modifier::BOLD),
        )),
        Rect::new(area.x, area.y, count_w.max(12), 1),
    );
    if area.width > total_w.saturating_add(36) {
        let mut x = area.right().saturating_sub(total_w);
        for (label, btn) in buttons {
            let w = u16::try_from(label.chars().count()).unwrap_or(10);
            let rect = Rect::new(x, area.y, w, 1);
            frame.render_widget(
                Paragraph::new(Span::styled(label, theme.pill_style(false))),
                rect,
            );
            state
                .layout_map
                .register_click(rect, HitTarget::DownloadTabAction(btn));
            x = x.saturating_add(w.saturating_add(1));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_job_row(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &mut AppState,
    job: &DownloadJobRecord,
    prog: Option<&DownloadProgress>,
    selected: bool,
    focused: bool,
    show_sparkline: bool,
) {
    let theme = state.theme;
    let row_bg = if selected && focused {
        theme.surface_subtle
    } else {
        theme.canvas_bg
    };
    let bar_bg = Style::new().bg(row_bg);
    frame.render_widget(Paragraph::new("").style(bar_bg), area);

    if show_sparkline {
        let [title_row, label_row, spark_row, bar_row, detail_row] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(2),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(area);
        render_job_title_line(frame, title_row, state, job, prog, selected, row_bg);
        if let Some(p) = prog {
            render_throughput_sparkline(frame, label_row, spark_row, state, job.id, p, row_bg);
        }
        render_job_bar_line(frame, bar_row, theme, job, prog, row_bg);
        render_job_detail_line(frame, detail_row, theme, job, prog, row_bg);
        return;
    }

    let [title_row, bar_row, detail_row] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(area);
    render_job_title_line(frame, title_row, state, job, prog, selected, row_bg);
    render_job_bar_line(frame, bar_row, theme, job, prog, row_bg);
    render_job_detail_line(frame, detail_row, theme, job, prog, row_bg);
}

fn render_throughput_sparkline(
    frame: &mut Frame<'_>,
    label_row: Rect,
    spark_row: Rect,
    state: &AppState,
    job_id: uuid::Uuid,
    prog: &DownloadProgress,
    bg: ratatui::style::Color,
) {
    let theme = state.theme;
    let throttled = prog.throttle_notice.is_some();
    let spark_color = if throttled {
        theme.warning
    } else {
        theme.accent
    };
    let cur_mb = bytes_to_mb(prog.speed_bytes_per_sec);
    let peak_bytes = state
        .downloads
        .peak_speed_bytes_per_sec(&job_id)
        .max(prog.speed_bytes_per_sec);
    let peak_mb = bytes_to_mb(peak_bytes);
    let label = Line::from(vec![
        Span::styled("   Throughput · ", Style::new().fg(theme.text_muted).bg(bg)),
        Span::styled(
            format!("Now {cur_mb:.1} MB/s"),
            Style::new()
                .fg(spark_color)
                .bg(bg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" · Peak {peak_mb:.1} MB/s"),
            Style::new().fg(theme.text_secondary).bg(bg),
        ),
    ]);
    frame.render_widget(Paragraph::new(label), label_row);

    let data: Vec<u64> = state
        .downloads
        .speed_history
        .get(&job_id)
        .filter(|ring| !ring.is_empty())
        .map_or_else(
            || vec![prog.speed_bytes_per_sec / 1024],
            |ring| ring.iter().copied().collect(),
        );
    let pad = 3_u16;
    let chart_w = spark_row.width.saturating_sub(pad + 2).max(12);
    let chart_area = Rect::new(
        spark_row.x.saturating_add(pad),
        spark_row.y,
        chart_w,
        spark_row.height,
    );
    let max_val = data.iter().copied().max().unwrap_or(1).max(1);
    let spark = Sparkline::default()
        .data(&data)
        .max(max_val)
        .style(Style::new().fg(spark_color).bg(bg));
    frame.render_widget(spark, chart_area);
}

fn render_job_title_line(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &mut AppState,
    job: &DownloadJobRecord,
    prog: Option<&DownloadProgress>,
    selected: bool,
    bg: ratatui::style::Color,
) {
    let theme = state.theme;
    let is_spinning = matches!(
        job.status,
        DownloadStatus::Downloading
            | DownloadStatus::FetchingSubtitles
            | DownloadStatus::Muxing
            | DownloadStatus::Verifying
    );
    let prefix_w = if is_spinning { 3_u16 } else { 0_u16 };
    let [spin_area, rest_area] =
        Layout::horizontal([Constraint::Length(prefix_w), Constraint::Min(10)]).areas(area);

    if is_spinning {
        let throbber = Throbber::default()
            .label(" ")
            .style(Style::new().bg(bg))
            .throbber_style(Style::new().fg(theme.accent).bg(bg))
            .throbber_set(throbber_widgets_tui::BRAILLE_SIX)
            .use_type(WhichUse::Spin);
        frame.render_stateful_widget(throbber, spin_area, &mut state.throbber_state);
    }

    let (glyph, color) = match job.status {
        DownloadStatus::Queued => ("○", theme.text_muted),
        DownloadStatus::Paused => ("⏸", theme.warning),
        DownloadStatus::Completed => ("✓", theme.success),
        DownloadStatus::Failed => ("✗", theme.danger),
        DownloadStatus::Cancelled => ("–", theme.text_secondary),
        DownloadStatus::Downloading
        | DownloadStatus::FetchingSubtitles
        | DownloadStatus::Muxing
        | DownloadStatus::Verifying => ("", theme.accent),
    };
    let metrics = if let Some(p) = prog {
        let pct = progress_pct(Some(p));
        let speed = bytes_to_mb(p.speed_bytes_per_sec);
        let eta = p
            .eta_secs
            .map_or_else(|| "ETA —".to_owned(), |s| format!("ETA {s}s"));
        format!(
            "  {pct}% · {speed:.1} MB/s · {}/{} conns · {eta}",
            p.active_connections, p.target_connections
        )
    } else {
        String::new()
    };
    let marker = if selected { "▸" } else { " " };
    let line = Line::from(vec![
        Span::styled(format!("{marker}{glyph} "), Style::new().fg(color).bg(bg)),
        Span::styled(
            job.title.clone(),
            Style::new()
                .fg(theme.text_primary)
                .bg(bg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("  [{}]", job.status.as_str()),
            Style::new().fg(color).bg(bg),
        ),
        Span::styled(metrics, Style::new().fg(theme.text_secondary).bg(bg)),
    ]);
    frame.render_widget(Paragraph::new(line), rest_area);
}

fn render_job_bar_line(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    job: &DownloadJobRecord,
    prog: Option<&DownloadProgress>,
    bg: ratatui::style::Color,
) {
    let status = job.status;
    let slots = if area.width >= 90 {
        CHUNK_SLOTS_WIDE
    } else {
        CHUNK_SLOTS_COMPACT
    };
    if let Some(p) = prog.filter(|p| !p.chunk_states.is_empty()) {
        let sampled = downsample_chunk_states(&p.chunk_states, slots);
        let mut spans = vec![Span::styled(
            "   Chunks ",
            Style::new().fg(theme.text_muted).bg(bg),
        )];
        for chunk in sampled {
            let (sym, fg) = chunk_symbol(theme, chunk);
            spans.push(Span::styled(sym, Style::new().fg(fg).bg(bg)));
        }
        let counts = p.chunks_total.map_or_else(
            || format!("  {} chunks", p.chunks_completed),
            |t| format!("  {}/{t} chunks", p.chunks_completed),
        );
        spans.push(Span::styled(
            counts,
            Style::new().fg(theme.text_secondary).bg(bg),
        ));
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
        return;
    }

    if let Some(p) = prog {
        let pct = progress_pct(Some(p));
        let ratio = (f64::from(pct) / 100.0).clamp(0.0, 1.0);
        let seg_label = match (p.segments_completed, p.segments_total) {
            (Some(done), Some(total)) => format!(" {done}/{total} segs"),
            _ => format!(" {pct}%"),
        };
        let [prefix, gauge_area, label_area] = Layout::horizontal([
            Constraint::Length(10),
            Constraint::Length(u16::try_from(slots).unwrap_or(24)),
            Constraint::Min(10),
        ])
        .areas(area);
        frame.render_widget(
            Paragraph::new(Span::styled(
                "   Stream ",
                Style::new().fg(theme.text_muted).bg(bg),
            )),
            prefix,
        );
        frame.render_widget(
            LineGauge::default()
                .ratio(ratio)
                .label("")
                .filled_symbol("━")
                .unfilled_symbol("─")
                .filled_style(Style::new().fg(theme.accent).bg(bg))
                .unfilled_style(Style::new().fg(theme.text_muted).bg(bg)),
            gauge_area,
        );
        frame.render_widget(
            Paragraph::new(Span::styled(
                seg_label,
                Style::new().fg(theme.text_secondary).bg(bg),
            )),
            label_area,
        );
    } else if job.status == DownloadStatus::Paused {
        let line = format_paused_line(job);
        frame.render_widget(
            Paragraph::new(Span::styled(line, Style::new().fg(theme.warning).bg(bg))),
            area,
        );
    } else if status == DownloadStatus::Queued {
        frame.render_widget(
            Paragraph::new(Span::styled(
                "   Waiting for worker slot...",
                Style::new().fg(theme.text_muted).bg(bg),
            )),
            area,
        );
    }
}

fn render_job_detail_line(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    job: &DownloadJobRecord,
    prog: Option<&DownloadProgress>,
    bg: ratatui::style::Color,
) {
    let line = if let Some(notice) = prog.and_then(|p| p.throttle_notice.as_deref()) {
        Line::from(Span::styled(
            format!("   ⚠ {notice}"),
            Style::new().fg(theme.warning).bg(bg),
        ))
    } else if let Some(err) = &job.error_message {
        Line::from(Span::styled(
            format!("   ✗ {err}"),
            Style::new().fg(theme.danger).bg(bg),
        ))
    } else if job.status == DownloadStatus::Completed {
        let dur = job.duration_secs.map_or_else(String::new, |s| {
            let mins = (s / 60.0).floor();
            let secs = (s % 60.0).round();
            format!(" · {mins:.0}m{secs:02.0}s")
        });
        Line::from(Span::styled(
            format!("   {}{dur}", job.output_path.display()),
            Style::new().fg(theme.success).bg(bg),
        ))
    } else if job.status == DownloadStatus::Paused {
        let note = if job.resumable {
            "   Partial workspace saved — press r to resume across restarts"
        } else {
            "   Non-resumable server — press r to restart from 0%"
        };
        Line::from(Span::styled(
            note,
            Style::new().fg(theme.text_secondary).bg(bg),
        ))
    } else if job.status == DownloadStatus::Cancelled {
        Line::from(Span::styled(
            "   Partial workspace retained — press r to resume",
            Style::new().fg(theme.text_muted).bg(bg),
        ))
    } else {
        Line::from(Span::styled(
            format!("   {}", job.output_path.display()),
            Style::new().fg(theme.text_muted).bg(bg),
        ))
    };
    frame.render_widget(Paragraph::new(line), area);
}

#[allow(clippy::cast_precision_loss)]
fn format_paused_line(job: &DownloadJobRecord) -> String {
    let done_mb = job.downloaded_bytes as f64 / 1_000_000.0;
    let progress = match job.total_bytes.filter(|&t| t > 0) {
        Some(total) => {
            let pct =
                (u128::from(job.downloaded_bytes).saturating_mul(100) / u128::from(total)).min(100);
            let total_mb = total as f64 / 1_000_000.0;
            format!("{pct}% ({done_mb:.0} / {total_mb:.0} MB)")
        }
        None => format!("{done_mb:.1} MB saved"),
    };
    if job.resumable {
        format!("   ⏸ Paused · {progress} · Press r to resume")
    } else {
        format!("   ⏸ Paused · {progress} · Non-resumable")
    }
}

const fn chunk_symbol(
    theme: Theme,
    state: ChunkVisualState,
) -> (&'static str, ratatui::style::Color) {
    let ascii = matches!(theme.mode, ThemeMode::AnsiBasic);
    match state {
        ChunkVisualState::Done => (if ascii { "#" } else { "█" }, theme.success),
        ChunkVisualState::Active => (if ascii { "=" } else { "▓" }, theme.accent),
        ChunkVisualState::Retrying => (if ascii { "~" } else { "▒" }, theme.warning),
        ChunkVisualState::Pending => (if ascii { "." } else { "░" }, theme.text_muted),
    }
}

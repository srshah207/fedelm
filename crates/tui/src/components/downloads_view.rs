//! WHAT: Studio-grade Downloads tab with aligned columns, row checkboxes, and live chunk charts.
//! WHY:  Replaces crowded bracketed/emoji rows with calm hierarchy, crisp glyphs, and instant scanability.
//! FLOW: `DownloadsState` -> Summary/action bar + scrolled 3/6-line cards -> `LayoutMap` hit targets.

use app_domain::chunk_planner::{downsample_chunk_states, ChunkVisualState};
use app_domain::download::{DownloadJobRecord, DownloadProgress, DownloadStatus};
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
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
const DETAIL_INDENT: &str = "          ";

pub fn render(frame: &mut Frame<'_>, area: Rect, state: &mut AppState) {
    let theme = state.theme;
    let focused = state.focus == FocusPane::Main;
    let list_h = area.height.saturating_sub(4);
    let list_w = area.width.saturating_sub(2);
    let heights: Vec<u16> = state
        .downloads
        .jobs
        .iter()
        .map(|j| card_height(state.downloads.live_progress.contains_key(&j.id), list_w))
        .collect();
    let (scroll_offset, has_below) = sync_scroll_offset(
        &mut state.downloads.scroll_offset,
        state.downloads.selected_job_idx,
        &heights,
        list_h,
    );
    let title = format_panel_title(scroll_offset, has_below);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style(focused))
        .style(theme.base_style())
        .title(Span::styled(
            title,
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
            Paragraph::new("  No downloads yet. Select a title in Library and press d.")
                .style(Style::new().fg(theme.text_secondary)),
            list_area,
        );
        return;
    }

    render_visible_jobs(frame, list_area, state, scroll_offset, focused);
}

fn render_visible_jobs(
    frame: &mut Frame<'_>,
    list_area: Rect,
    state: &mut AppState,
    scroll_offset: usize,
    focused: bool,
) {
    let mut y = list_area.y;
    let jobs = state.downloads.jobs.clone();
    for (idx, job) in jobs.iter().enumerate().skip(scroll_offset) {
        let prog = state.downloads.live_progress.get(&job.id).cloned();
        let show_sparkline = prog.is_some() && list_area.width >= 60;
        let card_h = card_height(prog.is_some(), list_area.width);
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
        // Register checkbox click after row click so reverse hit_test_click prioritizes `[ ]`.
        state
            .layout_map
            .register_click(card, HitTarget::DownloadTabRow(idx));
        state.layout_map.register_click(
            Rect::new(card.x.saturating_add(1), card.y, 4, 1),
            HitTarget::DownloadCheck(idx),
        );
        y = y.saturating_add(card_h);
    }
}

const fn card_height(has_live_progress: bool, list_width: u16) -> u16 {
    if has_live_progress && list_width >= 60 {
        6
    } else {
        3
    }
}

fn format_panel_title(scroll_offset: usize, has_below: bool) -> String {
    if scroll_offset == 0 && !has_below {
        " Downloads ".to_owned()
    } else {
        let up = if scroll_offset > 0 { "▲" } else { " " };
        let dn = if has_below { "▼" } else { " " };
        format!(" Downloads {up}{dn} ")
    }
}

fn sync_scroll_offset(
    scroll_offset: &mut usize,
    selected: usize,
    heights: &[u16],
    viewport_h: u16,
) -> (usize, bool) {
    if heights.is_empty() || viewport_h == 0 {
        *scroll_offset = 0;
        return (0, false);
    }
    let sel = selected.min(heights.len() - 1);
    let mut off = (*scroll_offset).min(heights.len() - 1);
    if sel < off {
        off = sel;
    }
    while off < sel {
        let used: u16 = heights[off..=sel]
            .iter()
            .fold(0u16, |acc, &h| acc.saturating_add(h));
        if used <= viewport_h {
            break;
        }
        off += 1;
    }
    *scroll_offset = off;
    let mut shown_h = 0u16;
    let mut shown = 0usize;
    for &h in &heights[off..] {
        if shown_h.saturating_add(h) > viewport_h {
            break;
        }
        shown_h = shown_h.saturating_add(h);
        shown += 1;
    }
    (off, off + shown < heights.len())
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
    let sel_count = state.downloads.selected_job_ids.len();
    let sel_prefix = if sel_count > 0 {
        format!("{sel_count} sel · ")
    } else {
        String::new()
    };
    let counts =
        format!(" {sel_prefix}Act {active} · P {paused} · Q {queued} · ✓{completed} · ✗{failed}");
    let buttons = [
        (" All(a) ", DownloadTabButton::ToggleAll),
        (" Pause(p) ", DownloadTabButton::Pause),
        (" Resume(r) ", DownloadTabButton::Resume),
        (" Cancel(c) ", DownloadTabButton::Cancel),
        (" Del(X) ", DownloadTabButton::Discard),
        (" Clr Done(C) ", DownloadTabButton::ClearCompleted),
        (" Clr Fail(F) ", DownloadTabButton::ClearFailed),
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
    if area.width > total_w.saturating_add(18) {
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
    frame.render_widget(Paragraph::new("").style(Style::new().bg(row_bg)), area);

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

    let [title_row, detail_row, divider_row] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(area);
    render_job_title_line(frame, title_row, state, job, prog, selected, row_bg);
    render_job_detail_line(frame, detail_row, theme, job, prog, row_bg);
    render_row_divider(frame, divider_row, theme, row_bg);
}

fn render_row_divider(frame: &mut Frame<'_>, area: Rect, theme: Theme, bg: Color) {
    let line = " ".repeat(2) + &"─".repeat(usize::from(area.width.saturating_sub(4)));
    frame.render_widget(
        Paragraph::new(Span::styled(
            line,
            Style::new().fg(theme.border_unfocused).bg(bg),
        )),
        area,
    );
}

fn render_throughput_sparkline(
    frame: &mut Frame<'_>,
    label_row: Rect,
    spark_row: Rect,
    state: &AppState,
    job_id: uuid::Uuid,
    prog: &DownloadProgress,
    bg: Color,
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
        Span::styled(
            format!("{DETAIL_INDENT}Throughput · "),
            Style::new().fg(theme.text_muted).bg(bg),
        ),
        Span::styled(
            format!("{cur_mb:.1} MB/s"),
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
    let pad = 10_u16;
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
    bg: Color,
) {
    let theme = state.theme;
    let (status_label, status_color) = status_meta(theme, job.status);
    let is_spinning = matches!(
        job.status,
        DownloadStatus::Downloading
            | DownloadStatus::FetchingSubtitles
            | DownloadStatus::Muxing
            | DownloadStatus::Verifying
    );

    let checked = state.downloads.selected_job_ids.contains(&job.id);
    let show_quality = area.width >= 78;
    let q_w = if show_quality { 7_u16 } else { 0_u16 };
    let status_w = if area.width >= 60 { 11_u16 } else { 0_u16 };
    let metric_w = if area.width >= 96 {
        24_u16
    } else if area.width >= 78 {
        18_u16
    } else {
        11_u16
    };

    let [gutter_area, glyph_area, title_area, q_area, status_area, metric_area] =
        Layout::horizontal([
            Constraint::Length(6),
            Constraint::Length(3),
            Constraint::Min(14),
            Constraint::Length(q_w),
            Constraint::Length(status_w),
            Constraint::Length(metric_w),
        ])
        .areas(area);

    render_job_gutter(frame, gutter_area, theme, selected, checked, bg);

    if is_spinning {
        let throbber = Throbber::default()
            .label(" ")
            .style(Style::new().bg(bg))
            .throbber_style(Style::new().fg(theme.accent).bg(bg))
            .throbber_set(throbber_widgets_tui::BRAILLE_SIX)
            .use_type(WhichUse::Spin);
        frame.render_stateful_widget(throbber, glyph_area, &mut state.throbber_state);
    } else {
        frame.render_widget(
            Paragraph::new(Span::styled(
                format!("{} ", status_glyph(job.status)),
                Style::new()
                    .fg(status_color)
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            )),
            glyph_area,
        );
    }

    let title = truncate_chars(
        &format_job_title(job),
        usize::from(title_area.width.saturating_sub(1)),
    );
    frame.render_widget(
        Paragraph::new(Span::styled(
            title,
            Style::new()
                .fg(theme.text_primary)
                .bg(bg)
                .add_modifier(Modifier::BOLD),
        )),
        title_area,
    );

    if show_quality {
        frame.render_widget(
            Paragraph::new(Span::styled(
                format!("{}p", job.quality.get()),
                Style::new().fg(theme.text_muted).bg(bg),
            )),
            q_area,
        );
    }

    if status_w > 0 {
        frame.render_widget(
            Paragraph::new(Span::styled(
                status_label,
                Style::new().fg(status_color).bg(bg),
            )),
            status_area,
        );
    }

    let right_metric = format_right_metric(job, prog);
    frame.render_widget(
        Paragraph::new(Span::styled(
            format!("{right_metric} "),
            Style::new().fg(theme.text_secondary).bg(bg),
        ))
        .alignment(Alignment::Right),
        metric_area,
    );
}

fn render_job_gutter(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    selected: bool,
    checked: bool,
    bg: Color,
) {
    let marker = if selected { "▸" } else { " " };
    let box_sym = if checked { "[✓]" } else { "[ ]" };
    let box_color = if checked {
        theme.accent
    } else {
        theme.text_muted
    };
    let box_mod = if checked {
        Modifier::BOLD
    } else {
        Modifier::empty()
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(marker, Style::new().fg(theme.accent).bg(bg)),
            Span::styled(
                box_sym,
                Style::new().fg(box_color).bg(bg).add_modifier(box_mod),
            ),
            Span::styled("  ", Style::new().bg(bg)),
        ])),
        area,
    );
}

fn render_job_bar_line(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    job: &DownloadJobRecord,
    prog: Option<&DownloadProgress>,
    bg: Color,
) {
    let slots = if area.width >= 96 {
        CHUNK_SLOTS_WIDE
    } else {
        CHUNK_SLOTS_COMPACT
    };
    if let Some(p) = prog.filter(|p| !p.chunk_states.is_empty()) {
        let sampled = downsample_chunk_states(&p.chunk_states, slots);
        let mut spans = vec![Span::styled(
            format!("{DETAIL_INDENT}Chunks "),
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

    let Some(p) = prog else {
        let _ = job;
        return;
    };
    let pct = progress_pct(Some(p));
    let ratio = (f64::from(pct) / 100.0).clamp(0.0, 1.0);
    let seg_label = match (p.segments_completed, p.segments_total) {
        (Some(done), Some(total)) => {
            format!(
                " {done}/{total} segs · {}/{} conns",
                p.active_connections, p.target_connections
            )
        }
        _ => format!(
            " {pct}% · {}/{} conns",
            p.active_connections, p.target_connections
        ),
    };
    let [prefix, gauge_area, label_area] = Layout::horizontal([
        Constraint::Length(17),
        Constraint::Length(u16::try_from(slots).unwrap_or(24)),
        Constraint::Min(10),
    ])
    .areas(area);
    frame.render_widget(
        Paragraph::new(Span::styled(
            format!("{DETAIL_INDENT}Stream "),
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
}

fn render_job_detail_line(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    job: &DownloadJobRecord,
    prog: Option<&DownloadProgress>,
    bg: Color,
) {
    let max_text = usize::from(area.width.saturating_sub(11));
    let (text, fg) = if let Some(notice) = prog.and_then(|p| p.throttle_notice.as_deref()) {
        (format!("⚠ {notice}"), theme.warning)
    } else if job.status == DownloadStatus::Paused {
        // Never show scary red error text for resumable paused rows.
        (format_paused_detail(job), theme.text_secondary)
    } else if job.status == DownloadStatus::Failed {
        let raw = job
            .error_message
            .as_deref()
            .unwrap_or("Download failed")
            .trim();
        let clean = raw.strip_prefix("network error: ").unwrap_or(raw);
        (format!("{clean} · press r to retry"), theme.danger)
    } else if job.status == DownloadStatus::Completed {
        let name = job.output_path.file_name().map_or_else(
            || job.output_path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let subs = job
            .subtitle_summary
            .as_deref()
            .map_or_else(String::new, |s| format!(" · {s}"));
        (format!("{name}{subs}"), theme.text_muted)
    } else if job.status == DownloadStatus::Cancelled {
        (
            "Partial files retained · press r to resume".to_owned(),
            theme.text_muted,
        )
    } else if job.status == DownloadStatus::Queued {
        ("Waiting for download slot…".to_owned(), theme.text_muted)
    } else {
        let name = job.output_path.file_name().map_or_else(
            || job.output_path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        (name, theme.text_muted)
    };
    let clipped = truncate_chars(&text, max_text);
    frame.render_widget(
        Paragraph::new(Span::styled(
            format!("{DETAIL_INDENT}{clipped}"),
            Style::new().fg(fg).bg(bg),
        )),
        area,
    );
}

fn format_job_title(job: &DownloadJobRecord) -> String {
    match (job.season_number, job.episode_number) {
        (Some(s), Some(e)) => {
            let code = format!("S{s:02}E{e:02}");
            if job.title.to_ascii_uppercase().contains(&code) {
                job.title.clone()
            } else {
                format!("{} · {code}", job.title)
            }
        }
        _ => job.title.clone(),
    }
}

#[allow(clippy::cast_precision_loss)]
fn format_right_metric(job: &DownloadJobRecord, prog: Option<&DownloadProgress>) -> String {
    if let Some(p) = prog {
        let pct = progress_pct(Some(p));
        let speed = bytes_to_mb(p.speed_bytes_per_sec);
        return match p.eta_secs {
            Some(eta) => format!("{pct}% · {speed:.1} MB/s · {eta}s"),
            None => format!("{pct}% · {speed:.1} MB/s"),
        };
    }
    match job.status {
        DownloadStatus::Completed => job.duration_secs.map_or_else(String::new, |s| {
            let mins = (s / 60.0).floor();
            let secs = (s % 60.0).round();
            format!("{mins:.0}m {secs:02.0}s")
        }),
        DownloadStatus::Paused => {
            let done_mb = job.downloaded_bytes as f64 / 1_000_000.0;
            if let Some(total) = job.total_bytes.filter(|&t| t > 0) {
                let pct = (u128::from(job.downloaded_bytes).saturating_mul(100)
                    / u128::from(total))
                .min(100);
                format!("{pct}% saved")
            } else {
                format!("{done_mb:.1} MB")
            }
        }
        DownloadStatus::Failed => short_error_tag(job.error_message.as_deref()),
        DownloadStatus::Queued => "Queued".to_owned(),
        DownloadStatus::Cancelled => "Retained".to_owned(),
        _ => String::new(),
    }
}

fn short_error_tag(err: Option<&str>) -> String {
    let raw = err.unwrap_or("");
    if raw.contains("403") {
        "HTTP 403".to_owned()
    } else if raw.contains("404") {
        "HTTP 404".to_owned()
    } else if raw.contains("429") {
        "HTTP 429".to_owned()
    } else if raw.contains("458") {
        "HTTP 458".to_owned()
    } else if raw.to_ascii_lowercase().contains("timeout") {
        "Timeout".to_owned()
    } else {
        String::new()
    }
}

#[allow(clippy::cast_precision_loss)]
fn format_paused_detail(job: &DownloadJobRecord) -> String {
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
        format!("{progress} · press r to resume")
    } else {
        format!("{progress} · non-resumable · r restarts")
    }
}

const fn status_glyph(status: DownloadStatus) -> &'static str {
    // Monochrome typographic glyphs prevent Windows Terminal emoji boxes (`⏸`).
    match status {
        DownloadStatus::Queued => "◦",
        DownloadStatus::Paused => "‖",
        DownloadStatus::Completed => "✓",
        DownloadStatus::Failed => "✗",
        DownloadStatus::Cancelled => "–",
        _ => "·",
    }
}

const fn status_meta(theme: Theme, status: DownloadStatus) -> (&'static str, Color) {
    match status {
        DownloadStatus::Queued => ("Queued", theme.text_muted),
        DownloadStatus::Paused => ("Paused", theme.warning),
        DownloadStatus::Completed => ("Completed", theme.success),
        DownloadStatus::Failed => ("Failed", theme.danger),
        DownloadStatus::Cancelled => ("Cancelled", theme.text_secondary),
        DownloadStatus::Downloading => ("Active", theme.accent),
        DownloadStatus::FetchingSubtitles => ("Subtitles", theme.accent),
        DownloadStatus::Muxing => ("Muxing", theme.accent),
        DownloadStatus::Verifying => ("Verifying", theme.accent),
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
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

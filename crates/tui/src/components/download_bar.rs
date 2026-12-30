//! WHAT: Persistent 1-line bottom download activity strip with `LineGauge` and `<80` compact mode.
//! WHY:  Keeps active transfer progress, speed, connections, and ETA visible across every tab.
//! FLOW: `DownloadsState` -> Active `LineGauge` or Idle/FFmpeg line -> Click switches to Tab 2.

use app_domain::download::{DownloadStatus, FfmpegCapabilities};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{LineGauge, Paragraph};
use ratatui::Frame;

use crate::layout_map::HitTarget;
use crate::state::AppState;

pub fn render_activity(frame: &mut Frame<'_>, area: Rect, state: &mut AppState) {
    let theme = state.theme;
    let bar_style = Style::new()
        .bg(theme.surface_subtle)
        .fg(theme.text_secondary);
    let active_job = state.downloads.jobs.iter().find(|j| {
        matches!(
            j.status,
            DownloadStatus::Downloading
                | DownloadStatus::FetchingSubtitles
                | DownloadStatus::Muxing
                | DownloadStatus::Verifying
        )
    });

    if let Some(job) = active_job {
        let queued = state.downloads.queued_count();
        let prog = state.downloads.live_progress.get(&job.id);
        if area.width < 80 {
            render_compact_active(frame, area, state, &job.title, prog, queued);
        } else {
            render_wide_active(frame, area, state, &job.title, prog, queued);
        }
    } else {
        render_idle(frame, area, state, bar_style);
    }

    state
        .layout_map
        .register_click(area, HitTarget::ActivityBar);
}

fn render_idle(frame: &mut Frame<'_>, area: Rect, state: &AppState, bar_style: Style) {
    let theme = state.theme;
    let paused = state.downloads.paused_count();
    let completed = state
        .downloads
        .jobs
        .iter()
        .filter(|j| j.status == DownloadStatus::Completed)
        .count();
    let line = if paused > 0 {
        Line::from(Span::styled(
            format!(" ⏸ {paused} paused · press 2 to resume"),
            Style::new().fg(theme.warning).bg(theme.surface_subtle),
        ))
    } else if let Some(caps) = &state.ffmpeg_caps {
        if !caps.is_ready() {
            Line::from(Span::styled(
                format!(
                    " ▲ FFmpeg missing · Install: {}",
                    FfmpegCapabilities::install_hint_for_os(state.os_hint)
                ),
                Style::new().fg(theme.warning).bg(theme.surface_subtle),
            ))
        } else if completed > 0 {
            Line::from(Span::styled(
                format!(" ○ Idle · 0 active downloads · {completed} completed"),
                bar_style,
            ))
        } else {
            Line::from(Span::styled(" ○ Idle · 0 active downloads", bar_style))
        }
    } else {
        Line::from(Span::styled(" ○ Idle · 0 active downloads", bar_style))
    };
    frame.render_widget(Paragraph::new(line).style(bar_style), area);
}

fn render_compact_active(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &AppState,
    title: &str,
    prog: Option<&app_domain::download::DownloadProgress>,
    queued: usize,
) {
    let theme = state.theme;
    let bar_style = Style::new().bg(theme.surface_subtle).fg(theme.text_primary);
    let pct = progress_pct(prog);
    let speed = prog.map_or_else(
        || "0.0MB/s".to_owned(),
        |p| format!("{:.1}MB/s", bytes_to_mb(p.speed_bytes_per_sec)),
    );
    let conns = prog.map_or_else(
        || "—".to_owned(),
        |p| format!("{}/{}", p.active_connections, p.target_connections),
    );
    let suffix = if queued > 0 {
        format!(" (+{queued})")
    } else {
        String::new()
    };
    let short_title: String = title.chars().take(18).collect();
    let text = format!(" ⬇ {short_title} {pct}% {speed} {conns}{suffix}");
    frame.render_widget(Paragraph::new(text).style(bar_style), area);
}

fn render_wide_active(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &AppState,
    title: &str,
    prog: Option<&app_domain::download::DownloadProgress>,
    queued: usize,
) {
    let theme = state.theme;
    let bg = Style::new().bg(theme.surface_subtle).fg(theme.text_primary);
    frame.render_widget(Paragraph::new("").style(bg), area);

    let title_part = format!(" ⬇ {title}");
    let title_w = u16::try_from(title_part.chars().count())
        .unwrap_or(20)
        .clamp(10, 32);
    let pct = progress_pct(prog);
    let ratio = (f64::from(pct) / 100.0).clamp(0.0, 1.0);
    let speed = prog.map_or_else(
        || "0.0 MB/s".to_owned(),
        |p| format!("{:.1} MB/s", bytes_to_mb(p.speed_bytes_per_sec)),
    );
    let conns = prog.map_or_else(
        || "—".to_owned(),
        |p| format!("{}/{} conns", p.active_connections, p.target_connections),
    );
    let eta = prog
        .and_then(|p| p.eta_secs)
        .map_or_else(|| "ETA —".to_owned(), |s| format!("ETA {s}s"));
    let queued_part = if queued > 0 {
        format!("  (+{queued} queued)")
    } else {
        String::new()
    };
    let throttled = prog.and_then(|p| p.throttle_notice.as_deref());
    let right_text = format!("  {pct}% · {speed} · {conns} · {eta}{queued_part}");
    let pill_w = throttled.map_or(0, |_| 13_u16);
    let right_w = u16::try_from(right_text.chars().count()).unwrap_or(36);

    let [left_area, gauge_area, right_area, pill_area] = Layout::horizontal([
        Constraint::Length(title_w),
        Constraint::Length(20),
        Constraint::Min(right_w.min(48)),
        Constraint::Length(pill_w),
    ])
    .areas(area);

    frame.render_widget(
        Paragraph::new(Span::styled(title_part, bg.add_modifier(Modifier::BOLD))),
        left_area,
    );
    let gauge = LineGauge::default()
        .ratio(ratio)
        .label("")
        .filled_symbol("━")
        .unfilled_symbol("─")
        .filled_style(Style::new().fg(theme.accent).bg(theme.surface_subtle))
        .unfilled_style(Style::new().fg(theme.text_muted).bg(theme.surface_subtle));
    frame.render_widget(gauge, gauge_area);
    frame.render_widget(Paragraph::new(Span::styled(right_text, bg)), right_area);
    if throttled.is_some() && pill_area.width > 0 {
        frame.render_widget(
            Paragraph::new(Span::styled(
                " ⚠ Throttled ",
                Style::new()
                    .fg(theme.warning)
                    .bg(theme.surface_subtle)
                    .add_modifier(Modifier::BOLD),
            )),
            pill_area,
        );
    }
}

pub(crate) fn progress_pct(prog: Option<&app_domain::download::DownloadProgress>) -> u16 {
    let Some(p) = prog else {
        return 0;
    };
    if let Some(total) = p.total_bytes.filter(|&t| t > 0) {
        let scaled = u128::from(p.bytes_downloaded).saturating_mul(100) / u128::from(total);
        return u16::try_from(scaled.min(100)).unwrap_or(100);
    }
    if let (Some(done), Some(total)) = (p.segments_completed, p.segments_total) {
        if total > 0 {
            let scaled = u64::from(done).saturating_mul(100) / u64::from(total);
            return u16::try_from(scaled.min(100)).unwrap_or(100);
        }
    }
    0
}

#[allow(clippy::cast_precision_loss)]
pub(crate) fn bytes_to_mb(bytes_per_sec: u64) -> f64 {
    bytes_per_sec as f64 / 1_000_000.0
}

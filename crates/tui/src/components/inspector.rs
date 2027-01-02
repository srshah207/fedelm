//! WHAT: Formatted right-hand Inspector drawer with poster slot, `tui-scrollview`, and action pills.
//! WHY:  Mirrors macOS Finder's rich detail inspector without crowding the catalog table.
//! FLOW: Selected `VodItem` -> Poster placeholder/live image + scrollable card + CTAs.

use app_domain::vod::{VodItem, VodKind};
use ratatui::layout::{Constraint, Layout, Rect, Size};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph, Wrap};
use ratatui::Frame;
use tui_scrollview::{ScrollView, ScrollViewState, ScrollbarVisibility};

use crate::layout_map::{HitTarget, ScrollTarget};
use crate::state::{AppState, FocusPane};
use crate::theme::Theme;

pub fn render(frame: &mut Frame<'_>, area: Rect, state: &mut AppState) {
    let theme = state.theme;
    let focused = state.focus == FocusPane::Inspector;
    let item_opt = state.library.selected_item().cloned();
    let verified_job = item_opt
        .as_ref()
        .and_then(|item| state.downloads.verified_job_for_vod(&item.id).cloned());
    let verified = verified_job.is_some();
    let sub_summary = verified_job
        .as_ref()
        .and_then(|j| j.subtitle_summary.clone());

    let inner_preview = Rect::new(
        area.x.saturating_add(1),
        area.y.saturating_add(1),
        area.width.saturating_sub(2),
        area.height.saturating_sub(2),
    );
    let poster_h =
        u16::try_from((usize::from(inner_preview.height) * 54 / 100).clamp(7, 22)).unwrap_or(14);
    let details_h = inner_preview.height.saturating_sub(poster_h + 2);
    let built_details = item_opt.as_ref().map(|item| {
        let p = build_details_paragraph(
            theme,
            item,
            verified,
            sub_summary.as_deref(),
            inner_preview.width,
        );
        let text_w = inner_preview.width.saturating_sub(1).max(1);
        let full_h = u16::try_from(p.line_count(text_w)).unwrap_or(u16::MAX);
        let max_scroll = full_h.saturating_sub(details_h);
        (p, text_w, full_h, max_scroll)
    });

    let title = match built_details.as_ref().map(|(_, _, _, m)| *m) {
        Some(max_scroll) if max_scroll > 0 => {
            let clamped = state.library.inspector_scroll.min(max_scroll);
            state.library.inspector_scroll = clamped;
            let up = if clamped > 0 { "▲" } else { " " };
            let dn = if clamped < max_scroll { "▼" } else { " " };
            format!(" Inspector {up}{dn} ")
        }
        _ => {
            state.library.inspector_scroll = 0;
            " Inspector ".to_owned()
        }
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style(focused))
        .style(theme.sidebar_style())
        .title(Span::styled(
            title,
            Style::new()
                .fg(theme.text_secondary)
                .add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height < 4 || inner.width < 12 {
        return;
    }

    let (Some(item), Some((paragraph, text_w, full_h, _))) = (item_opt, built_details) else {
        if state.library.is_loading {
            render_inspector_skeleton(frame, inner, state);
            return;
        }
        frame.render_widget(
            Paragraph::new(" Select a title to inspect details.")
                .style(Style::new().fg(theme.text_secondary))
                .wrap(Wrap { trim: false }),
            inner,
        );
        return;
    };

    // Register wheel scroll over the entire Inspector panel (poster + details).
    state
        .layout_map
        .register_scroll_zone(ScrollTarget::Inspector, inner);

    let [poster_area, details_area, cta_area] = Layout::vertical([
        Constraint::Length(poster_h),
        Constraint::Min(3),
        Constraint::Length(2),
    ])
    .areas(inner);

    render_poster_slot(frame, poster_area, state, &item);
    let content_h = full_h.max(details_area.height);
    let max_scroll = full_h.saturating_sub(details_area.height);
    let scroll_y = state.library.inspector_scroll.min(max_scroll);
    state.library.inspector_scroll = scroll_y;
    let mut sv = ScrollView::new(Size::new(text_w, content_h))
        .horizontal_scrollbar_visibility(ScrollbarVisibility::Never);
    sv.render_widget(paragraph, Rect::new(0, 0, text_w, content_h));
    let mut sv_state = ScrollViewState::with_offset(ratatui::layout::Position::new(0, scroll_y));
    frame.render_stateful_widget(sv, details_area, &mut sv_state);
    render_ctas(frame, cta_area, state, item.kind, verified);
}

fn render_inspector_skeleton(frame: &mut Frame<'_>, area: Rect, state: &AppState) {
    let theme = state.theme;
    let pulse = state.tick_count % 4 < 2;
    let fg_a = if pulse {
        theme.surface_subtle
    } else {
        theme.text_muted
    };
    let fg_b = theme.border_unfocused;
    let [poster, details] =
        Layout::vertical([Constraint::Length(7), Constraint::Min(3)]).areas(area);
    let poster_box = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(fg_b))
        .style(Style::new().bg(theme.sidebar_bg));
    let pi = poster_box.inner(poster);
    frame.render_widget(poster_box, poster);
    if pi.height >= 2 && pi.width >= 6 {
        let w = usize::from(pi.width.saturating_sub(4)).min(14);
        frame.render_widget(
            Paragraph::new("█".repeat(w))
                .alignment(ratatui::layout::Alignment::Center)
                .style(Style::new().fg(fg_a)),
            Rect::new(pi.x, pi.y + pi.height / 2, pi.width, 1),
        );
    }
    let w_long = usize::from(details.width.saturating_sub(2)).min(26);
    let w_mid = (w_long * 3) / 4;
    let w_short = w_long / 2;
    let lines = vec![
        Line::from(Span::styled("█".repeat(w_long), Style::new().fg(fg_a))),
        Line::from(Span::styled("█".repeat(w_short), Style::new().fg(fg_b))),
        Line::raw(""),
        Line::from(Span::styled("█".repeat(w_mid), Style::new().fg(fg_b))),
        Line::from(Span::styled("█".repeat(w_long), Style::new().fg(fg_a))),
        Line::from(Span::styled("█".repeat(w_mid), Style::new().fg(fg_b))),
    ];
    frame.render_widget(Paragraph::new(lines), details);
}

fn render_poster_slot(frame: &mut Frame<'_>, area: Rect, state: &mut AppState, item: &VodItem) {
    let theme = state.theme;

    #[cfg(feature = "poster-preview")]
    if let Some(url) = &item.poster_url {
        if let Some(proto) = state.poster_cache.get_mut(url) {
            // Render artwork edge-to-edge without an inner border cage, preserving 2:3 framing.
            let img =
                ratatui_image::StatefulImage::default().resize(ratatui_image::Resize::Fit(None));
            frame.render_stateful_widget(img, area, proto);
            return;
        }
    }

    let frame_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(theme.border_unfocused));
    let inner = frame_block.inner(area);
    frame.render_widget(frame_block, area);

    let _ = &item;
    let label = if state.poster_cache.is_live()
        && item
            .poster_url
            .as_ref()
            .is_some_and(|u| !state.poster_cache.is_failed(u))
    {
        "Loading poster..."
    } else {
        "[ No Poster ]"
    };
    let y_pad = inner.height / 2;
    let row = Rect::new(inner.x, inner.y.saturating_add(y_pad), inner.width, 1);
    frame.render_widget(
        Paragraph::new(label)
            .alignment(ratatui::layout::Alignment::Center)
            .style(Style::new().fg(theme.text_muted)),
        row,
    );
}

fn build_details_paragraph(
    theme: Theme,
    item: &VodItem,
    verified: bool,
    sub_summary: Option<&str>,
    width: u16,
) -> Paragraph<'static> {
    let year = item.year.map_or_else(|| "—".to_owned(), |y| y.to_string());
    let rating = item
        .rating
        .map_or_else(|| "—".to_owned(), |r| format!("★ {r:.1}"));
    let kind = match item.kind {
        VodKind::Series => "Series",
        VodKind::Movie => "Movie",
    };
    let genres = if item.genres.is_empty() {
        "—".to_owned()
    } else {
        item.genres.join(", ")
    };
    let cast = if item.actors.is_empty() {
        "—".to_owned()
    } else {
        item.actors.join(", ")
    };

    let lines = vec![
        Line::from(Span::styled(
            item.name.clone(),
            Style::new()
                .fg(theme.text_primary)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            format!("{year} · {rating} · {kind}"),
            Style::new().fg(theme.accent),
        )),
        Line::from(Span::styled(
            "─".repeat(usize::from(width.saturating_sub(2))),
            Style::new().fg(theme.border_unfocused),
        )),
        meta_line("Genre:    ", genres, theme),
        meta_line(
            "Director: ",
            item.director.as_deref().unwrap_or("—").to_owned(),
            theme,
        ),
        meta_line("Cast:     ", cast, theme),
        meta_line(
            "Added:    ",
            item.added_at.as_deref().unwrap_or("—").to_owned(),
            theme,
        ),
        Line::from(vec![
            Span::styled("Disk:     ", Style::new().fg(theme.text_muted)),
            if verified {
                Span::styled("✓ Verified on disk", Style::new().fg(theme.success))
            } else {
                Span::styled("Not downloaded", Style::new().fg(theme.text_secondary))
            },
        ]),
        Line::from(vec![
            Span::styled("Subs:     ", Style::new().fg(theme.text_muted)),
            if let Some(summary) = sub_summary {
                Span::styled(summary.to_owned(), Style::new().fg(theme.accent))
            } else {
                Span::styled("—", Style::new().fg(theme.text_secondary))
            },
        ]),
        Line::raw(""),
        Line::from(Span::styled(
            "SYNOPSIS",
            Style::new()
                .fg(theme.text_muted)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            item.description
                .as_deref()
                .unwrap_or("No synopsis provided by portal.")
                .to_owned(),
            Style::new().fg(theme.text_primary),
        )),
    ];
    Paragraph::new(lines).wrap(Wrap { trim: false })
}

fn meta_line(label: &'static str, value: String, theme: Theme) -> Line<'static> {
    Line::from(vec![
        Span::styled(label, Style::new().fg(theme.text_muted)),
        Span::styled(value, Style::new().fg(theme.text_primary)),
    ])
}

fn render_ctas(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &mut AppState,
    kind: VodKind,
    verified: bool,
) {
    let theme = state.theme;
    let [_, btn_row] = Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(area);
    if verified {
        let [play_area, embed_area, dl_area] = Layout::horizontal([
            Constraint::Length(12),
            Constraint::Length(14),
            Constraint::Min(10),
        ])
        .spacing(1)
        .areas(btn_row);
        frame.render_widget(
            Paragraph::new(" ▶ Play (p)").style(theme.pill_style(true)),
            play_area,
        );
        frame.render_widget(
            Paragraph::new(" + Embed Subs").style(theme.pill_style(false)),
            embed_area,
        );
        frame.render_widget(
            Paragraph::new(" ⬇ DL (d)").style(theme.pill_style(false)),
            dl_area,
        );
        state
            .layout_map
            .register_click(play_area, HitTarget::InspectorPlayBtn);
        state
            .layout_map
            .register_click(embed_area, HitTarget::InspectorEmbedSubsBtn);
        state
            .layout_map
            .register_click(dl_area, HitTarget::InspectorDownloadBtn);
        return;
    }
    if kind == VodKind::Series {
        let [play_area, seasons_area, dl_area] = Layout::horizontal([
            Constraint::Length(12),
            Constraint::Length(15),
            Constraint::Min(10),
        ])
        .spacing(1)
        .areas(btn_row);
        frame.render_widget(
            Paragraph::new(" ▶ Play (p)").style(theme.pill_style(true)),
            play_area,
        );
        frame.render_widget(
            Paragraph::new(" ▸ Seasons").style(theme.pill_style(false)),
            seasons_area,
        );
        frame.render_widget(
            Paragraph::new(" ⬇ DL (d)").style(theme.pill_style(false)),
            dl_area,
        );
        state
            .layout_map
            .register_click(play_area, HitTarget::InspectorPlayBtn);
        state
            .layout_map
            .register_click(seasons_area, HitTarget::InspectorSeasonsBtn);
        state
            .layout_map
            .register_click(dl_area, HitTarget::InspectorDownloadBtn);
    } else {
        let [play_area, dl_area, _] = Layout::horizontal([
            Constraint::Length(13),
            Constraint::Length(16),
            Constraint::Fill(1),
        ])
        .spacing(1)
        .areas(btn_row);
        frame.render_widget(
            Paragraph::new(" ▶ Play (p) ").style(theme.pill_style(true)),
            play_area,
        );
        frame.render_widget(
            Paragraph::new(" ⬇ Download (d) ").style(theme.pill_style(false)),
            dl_area,
        );
        state
            .layout_map
            .register_click(play_area, HitTarget::InspectorPlayBtn);
        state
            .layout_map
            .register_click(dl_area, HitTarget::InspectorDownloadBtn);
    }
}

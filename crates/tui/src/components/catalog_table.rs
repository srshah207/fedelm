//! WHAT: Searchable, sortable VOD catalog table with loading throbber and pagination footer.
//! WHY:  Renders large catalogs responsively with clickable sort headers and lazy scroll hints.
//! FLOW: `LibraryState` -> Search toolbar + `Table` + footer -> `LayoutMap` click regions.

use app_domain::vod::{SortDirection, SortField, VodKind};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Cell, Paragraph, Row, Table, TableState};
use ratatui::Frame;
use throbber_widgets_tui::{Throbber, WhichUse};

use crate::layout_map::{HitTarget, ScrollTarget};
use crate::state::{AppState, FocusPane};

pub fn render(frame: &mut Frame<'_>, area: Rect, state: &mut AppState) {
    let theme = state.theme;
    let focused = state.focus == FocusPane::Main;
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style(focused))
        .style(theme.base_style())
        .title(Span::styled(
            " Library ",
            Style::new()
                .fg(theme.text_primary)
                .add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height < 3 || inner.width < 12 {
        return;
    }

    let [toolbar, sep, table_area, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .areas(inner);

    render_toolbar(frame, toolbar, state);
    frame.render_widget(
        Paragraph::new("─".repeat(usize::from(sep.width)))
            .style(Style::new().fg(theme.border_unfocused)),
        sep,
    );
    render_table(frame, table_area, state, focused);
    render_footer(frame, footer, state);
}

fn render_toolbar(frame: &mut Frame<'_>, area: Rect, state: &mut AppState) {
    let theme = state.theme;
    let arrow = match state.library.sort.direction {
        SortDirection::Asc => "▲",
        SortDirection::Desc => "▼",
    };
    let sort_label = format!(
        " Sort: {} {arrow} ",
        capitalize(state.library.sort.field.sortby_param())
    );
    let sort_w = u16::try_from(sort_label.chars().count()).unwrap_or(14);
    let [search_area, _, sort_area] = Layout::horizontal([
        Constraint::Min(12),
        Constraint::Length(1),
        Constraint::Length(sort_w),
    ])
    .areas(area);

    let mut search = state.library.search_input.clone();
    let search_bg = if state.library.search_focused {
        theme.sheet_bg
    } else {
        theme.surface_subtle
    };
    search.set_style(Style::new().fg(theme.text_primary).bg(search_bg));
    search.set_cursor_line_style(Style::new().bg(search_bg));
    search.set_placeholder_style(Style::new().fg(theme.text_muted).bg(search_bg));
    frame.render_widget(&search, search_area);
    state
        .layout_map
        .register_click(search_area, HitTarget::SearchBar);

    frame.render_widget(
        Paragraph::new(Span::styled(sort_label, theme.pill_style(false))),
        sort_area,
    );
    state
        .layout_map
        .register_click(sort_area, HitTarget::SortPill);
}

#[allow(clippy::too_many_lines)]
fn render_table(frame: &mut Frame<'_>, area: Rect, state: &mut AppState, focused: bool) {
    let theme = state.theme;
    state
        .layout_map
        .register_scroll_zone(ScrollTarget::MainList, area);

    if state.library.items.is_empty() {
        if state.providers.is_empty() {
            render_welcome_card(frame, area, state);
            return;
        }
        if state.library.is_loading {
            render_skeleton_rows(frame, area, state);
            return;
        }
        let line = Line::from(Span::styled(
            " No matching VOD items found.",
            Style::new().fg(theme.text_secondary),
        ));
        frame.render_widget(Paragraph::new(vec![Line::raw(""), line]), area);
        return;
    }

    let col_widths = [
        Constraint::Min(20),
        Constraint::Length(8),
        Constraint::Length(6),
        Constraint::Length(6),
        Constraint::Length(12),
    ];
    let header_specs = [
        ("Title", SortField::Name),
        ("Kind", SortField::Name),
        ("Year", SortField::Year),
        ("★", SortField::Rating),
        ("Added", SortField::Added),
    ];
    let header_cells: Vec<Cell<'_>> = header_specs
        .iter()
        .map(|(label, field)| {
            let active = state.library.sort.field == *field && *label != "Kind";
            let style = if active {
                Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)
            } else {
                Style::new()
                    .fg(theme.text_secondary)
                    .add_modifier(Modifier::BOLD)
            };
            Cell::from(*label).style(style)
        })
        .collect();
    let header = Row::new(header_cells).height(1);

    let header_rects =
        Layout::horizontal(col_widths).split(Rect::new(area.x, area.y, area.width, 1));
    state
        .layout_map
        .register_click(header_rects[0], HitTarget::CatalogHeader(SortField::Name));
    state
        .layout_map
        .register_click(header_rects[2], HitTarget::CatalogHeader(SortField::Year));
    state
        .layout_map
        .register_click(header_rects[3], HitTarget::CatalogHeader(SortField::Rating));
    state
        .layout_map
        .register_click(header_rects[4], HitTarget::CatalogHeader(SortField::Added));

    let rows: Vec<Row<'_>> = state
        .library
        .items
        .iter()
        .enumerate()
        .map(|(idx, item)| {
            let selected = idx == state.library.selected_row;
            let prefix = if selected { "▸ " } else { "  " };
            let kind = match item.kind {
                VodKind::Series => "Series",
                VodKind::Movie => "Movie",
            };
            let year = item.year.map_or_else(|| "—".to_owned(), |y| y.to_string());
            let rating = item
                .rating
                .map_or_else(|| "—".to_owned(), |r| format!("{r:.1}"));
            let added = item
                .added_at
                .as_deref()
                .map_or("—", |s| s.get(..10).unwrap_or(s));
            Row::new(vec![
                Cell::from(format!("{prefix}{}", item.name)),
                Cell::from(kind),
                Cell::from(year),
                Cell::from(rating),
                Cell::from(added),
            ])
            .style(theme.row_style(selected, focused))
        })
        .collect();

    let table = Table::new(rows, col_widths).header(header);
    let mut table_state = TableState::default().with_selected(Some(state.library.selected_row));
    frame.render_stateful_widget(table, area, &mut table_state);

    let visible_rows = usize::from(area.height.saturating_sub(1));
    let offset = table_state.offset();
    let remaining = state.library.items.len().saturating_sub(offset);
    for i in 0..remaining.min(visible_rows) {
        let row_y = area.y.saturating_add(1 + u16::try_from(i).unwrap_or(0));
        state.layout_map.register_click(
            Rect::new(area.x, row_y, area.width, 1),
            HitTarget::CatalogRow(offset + i),
        );
    }
}

fn render_footer(frame: &mut Frame<'_>, area: Rect, state: &mut AppState) {
    let theme = state.theme;
    if state.library.is_loading {
        let throbber = Throbber::default()
            .label(format!(" Loading page {}...", state.library.current_page))
            .style(Style::new().fg(theme.text_secondary))
            .throbber_style(Style::new().fg(theme.accent))
            .throbber_set(throbber_widgets_tui::BRAILLE_SIX)
            .use_type(WhichUse::Spin);
        frame.render_stateful_widget(throbber, area, &mut state.throbber_state);
        return;
    }

    let more_hint = if state.library.has_more {
        " · Scroll for more"
    } else {
        ""
    };
    let text = format!(
        " Showing {} of {} · Page {}{more_hint}",
        state.library.items.len(),
        state.library.total_items,
        state.library.current_page
    );
    frame.render_widget(
        Paragraph::new(text).style(Style::new().fg(theme.text_muted)),
        area,
    );
}

fn render_welcome_card(frame: &mut Frame<'_>, area: Rect, state: &mut AppState) {
    let theme = state.theme;
    let card_w = area.width.saturating_sub(4).clamp(28, 68);
    let card_h = area.height.saturating_sub(2).clamp(5, 9);
    let [_, mid_v, _] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(card_h),
        Constraint::Fill(1),
    ])
    .areas(area);
    let [_, card, _] = Layout::horizontal([
        Constraint::Fill(1),
        Constraint::Length(card_w),
        Constraint::Fill(1),
    ])
    .areas(mid_v);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(theme.border_unfocused))
        .style(theme.sheet_style());
    let inner = block.inner(card);
    frame.render_widget(block, card);
    if inner.height < 5 || inner.width < 24 {
        return;
    }

    let [title_r, sub_r, _, cta_r] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(2),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(inner);

    frame.render_widget(
        Paragraph::new(Span::styled(
            "Welcome to Fedelm",
            Style::new()
                .fg(theme.text_primary)
                .add_modifier(Modifier::BOLD),
        ))
        .alignment(ratatui::layout::Alignment::Center),
        title_r,
    );
    frame.render_widget(
        Paragraph::new("Three-pane Stalker VOD studio,\nparallel engine & subtitle archiver.")
            .alignment(ratatui::layout::Alignment::Center)
            .style(Style::new().fg(theme.text_secondary)),
        sub_r,
    );

    let buttons = [
        (" + Add Stalker Portal (n) ", HitTarget::AddProvider, true),
        (" Palette (Ctrl+K) ", HitTarget::SpotlightPill, false),
        (" Shortcuts (?) ", HitTarget::OpenHelp, false),
    ];
    let total_w: u16 = buttons
        .iter()
        .map(|(lbl, _, _)| u16::try_from(lbl.chars().count()).unwrap_or(12) + 1)
        .sum::<u16>()
        .saturating_sub(1);
    let mut x = if inner.width > total_w {
        inner.x.saturating_add((inner.width - total_w) / 2)
    } else {
        inner.x
    };
    for (label, target, primary) in buttons {
        let w = u16::try_from(label.chars().count()).unwrap_or(12);
        if x.saturating_add(w) > inner.right() {
            break;
        }
        let rect = Rect::new(x, cta_r.y, w, 1);
        frame.render_widget(
            Paragraph::new(Span::styled(label, theme.pill_style(primary))),
            rect,
        );
        state.layout_map.register_click(rect, target);
        x = x.saturating_add(w.saturating_add(1));
    }
}

fn render_skeleton_rows(frame: &mut Frame<'_>, area: Rect, state: &AppState) {
    let theme = state.theme;
    let phase = usize::try_from(state.tick_count % 6).unwrap_or(0);
    let header_line = Line::from(Span::styled(
        "  Loading catalog...",
        Style::new()
            .fg(theme.text_muted)
            .add_modifier(Modifier::BOLD),
    ));
    let mut lines = vec![header_line, Line::raw("")];
    let widths = [22_usize, 18, 25, 16, 20, 14];
    for (row_idx, title_w) in widths.into_iter().enumerate() {
        let shimmer = (row_idx + phase) % 3 == 0;
        let primary_fg = if shimmer {
            theme.text_secondary
        } else {
            theme.surface_subtle
        };
        let secondary_fg = if shimmer {
            theme.text_muted
        } else {
            theme.border_unfocused
        };
        let bar = format!(
            "  {:<26}  ",
            "█".repeat(title_w.min(usize::from(area.width.saturating_sub(24))))
        );
        lines.push(Line::from(vec![
            Span::styled(bar, Style::new().fg(primary_fg)),
            Span::styled("██████  ", Style::new().fg(secondary_fg)),
            Span::styled("████  ", Style::new().fg(secondary_fg)),
            Span::styled("████", Style::new().fg(secondary_fg)),
        ]));
        lines.push(Line::raw(""));
    }
    frame.render_widget(Paragraph::new(lines), area);
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
    }
}

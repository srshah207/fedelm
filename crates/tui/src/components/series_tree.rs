//! WHAT: macOS Finder-style Season -> Episode -> File drill-down outline powered by `tui-tree-widget`.
//! WHY:  Lets users browse seasons lazily and multi-select episodes cleanly with `Space`/`a`.
//! FLOW: `SeriesDrillDown` -> `TreeItem<String>` hierarchy -> `Tree` widget + selection footer.

use app_domain::vod::Season;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};
use ratatui::Frame;
use throbber_widgets_tui::{Throbber, WhichUse};
use tui_tree_widget::{Tree, TreeItem};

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
            " Series Outline ",
            Style::new()
                .fg(theme.text_primary)
                .add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height < 3 {
        return;
    }

    let [crumb_area, sep_area, tree_area, footer_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .areas(inner);

    let Some(drill) = state.library.drill_down.as_mut() else {
        return;
    };

    let back_rect = Rect::new(crumb_area.x, crumb_area.y, 12.min(crumb_area.width), 1);
    let crumb = Line::from(vec![
        Span::styled(
            " ← Library ",
            Style::new().fg(theme.accent).add_modifier(Modifier::BOLD),
        ),
        Span::styled("› ", Style::new().fg(theme.text_muted)),
        Span::styled(
            drill.vod.name.clone(),
            Style::new()
                .fg(theme.text_primary)
                .add_modifier(Modifier::BOLD),
        ),
    ]);
    frame.render_widget(Paragraph::new(crumb), crumb_area);
    state
        .layout_map
        .register_click(back_rect, HitTarget::BackToCatalog);

    frame.render_widget(
        Paragraph::new("─".repeat(usize::from(sep_area.width)))
            .style(Style::new().fg(theme.border_unfocused)),
        sep_area,
    );

    let items = build_tree_items(drill);
    state
        .layout_map
        .register_scroll_zone(ScrollTarget::MainList, tree_area);

    if items.is_empty() {
        let (msg, color) = if drill.is_loading {
            (" Loading seasons...".to_owned(), theme.text_secondary)
        } else if let Some(err) = &drill.last_error {
            (format!(" Failed to load: {err} (Esc Back)"), theme.danger)
        } else {
            (
                " No seasons found for this title.".to_owned(),
                theme.text_muted,
            )
        };
        frame.render_widget(Paragraph::new(msg).style(Style::new().fg(color)), tree_area);
    } else if let Ok(tree) = Tree::new(&items) {
        let tree = tree
            .style(Style::new().fg(theme.text_primary))
            .highlight_style(theme.row_style(true, focused))
            .highlight_symbol("▸ ");
        frame.render_stateful_widget(tree, tree_area, &mut drill.tree_state);
    }

    if drill.is_loading {
        let throbber = Throbber::default()
            .label(" Loading...")
            .style(Style::new().fg(theme.text_secondary))
            .throbber_style(Style::new().fg(theme.accent))
            .throbber_set(throbber_widgets_tui::BRAILLE_SIX)
            .use_type(WhichUse::Spin);
        frame.render_stateful_widget(throbber, footer_area, &mut state.throbber_state);
    } else if let Some(err) = &drill.last_error {
        let text = format!(" Error: {err} · Esc Back");
        frame.render_widget(
            Paragraph::new(text).style(Style::new().fg(theme.danger)),
            footer_area,
        );
    } else {
        let count = drill.selected_episode_ids.len();
        let text =
            format!(" {count} selected · p Play · Space Toggle · a Season · d DL · Esc Back");
        frame.render_widget(
            Paragraph::new(text).style(Style::new().fg(theme.text_muted)),
            footer_area,
        );
    }
}

/// Formats a season heading without duplicating `"Season N — Season N"`.
#[must_use]
pub fn format_season_label(season: &Season) -> String {
    let base = format!("Season {}", season.number);
    let trimmed = season.name.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(&base) {
        base
    } else {
        format!("{base} — {trimmed}")
    }
}

fn build_tree_items(drill: &crate::state::SeriesDrillDown) -> Vec<TreeItem<'static, String>> {
    let mut seasons_out = Vec::with_capacity(drill.seasons.len());
    for season in &drill.seasons {
        let season_key = format!("s:{}", season.id);
        let label = format_season_label(season);
        let ep_children = drill
            .episodes_by_season
            .get(&season.id)
            .map(|eps| {
                eps.iter()
                    .map(|ep| {
                        let mark = if drill.selected_episode_ids.contains(&ep.id) {
                            "[✓]"
                        } else {
                            "[ ]"
                        };
                        let ep_label = format!(
                            "{mark} S{:02}E{:02} — {}",
                            season.number, ep.number, ep.name
                        );
                        let ep_key = format!("e:{}", ep.id);
                        let file_children = drill
                            .files_by_episode
                            .get(&ep.id)
                            .map(|files| {
                                files
                                    .iter()
                                    .map(|f| {
                                        let q = f.quality.map_or_else(
                                            || "auto".to_owned(),
                                            |h| format!("{}p", h.get()),
                                        );
                                        TreeItem::new_leaf(
                                            format!("f:{}", f.id),
                                            format!("{} ({q})", f.name),
                                        )
                                    })
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default();
                        TreeItem::new(ep_key.clone(), ep_label.clone(), file_children)
                            .unwrap_or_else(|_| TreeItem::new_leaf(ep_key, ep_label))
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        seasons_out.push(
            TreeItem::new(season_key.clone(), label.clone(), ep_children)
                .unwrap_or_else(|_| TreeItem::new_leaf(season_key, label)),
        );
    }
    seasons_out
}

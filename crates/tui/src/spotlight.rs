//! WHAT: Spotlight (`Ctrl+K`) command registry and `nucleo-matcher` fuzzy ranking.
//! WHY:  Gives instant keyboard-driven access to tabs, sorting, providers, and theme toggles.
//! FLOW: Query string -> `Pattern::parse` + `Matcher` -> Ranked `MatchedCommand` list.

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpotlightCommandId {
    SwitchLibrary,
    SwitchDownloads,
    SwitchProviders,
    AddProvider,
    TestActiveConnection,
    OpenSubtitleSettings,
    ToggleInspector,
    ToggleTheme,
    SortByAdded,
    SortByName,
    SortByRating,
    SortByYear,
    ClearCompletedDownloads,
    OpenHelp,
    RequestQuit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpotlightCommand {
    pub id: SpotlightCommandId,
    pub title: &'static str,
    pub category: &'static str,
    pub shortcut: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchedCommand {
    pub command: SpotlightCommand,
    pub score: u32,
    pub indices: Vec<u32>,
}

pub const COMMANDS: &[SpotlightCommand] = &[
    SpotlightCommand {
        id: SpotlightCommandId::SwitchLibrary,
        title: "Switch to Library",
        category: "Navigate",
        shortcut: "1",
    },
    SpotlightCommand {
        id: SpotlightCommandId::SwitchDownloads,
        title: "Switch to Downloads",
        category: "Navigate",
        shortcut: "2",
    },
    SpotlightCommand {
        id: SpotlightCommandId::SwitchProviders,
        title: "Switch to Providers",
        category: "Navigate",
        shortcut: "3",
    },
    SpotlightCommand {
        id: SpotlightCommandId::AddProvider,
        title: "Add Provider",
        category: "Providers",
        shortcut: "n",
    },
    SpotlightCommand {
        id: SpotlightCommandId::TestActiveConnection,
        title: "Test Active Connection",
        category: "Providers",
        shortcut: "t",
    },
    SpotlightCommand {
        id: SpotlightCommandId::OpenSubtitleSettings,
        title: "Subtitle & OpenSubtitles Settings",
        category: "Providers",
        shortcut: "S",
    },
    SpotlightCommand {
        id: SpotlightCommandId::ToggleInspector,
        title: "Toggle Inspector",
        category: "View",
        shortcut: "i",
    },
    SpotlightCommand {
        id: SpotlightCommandId::ToggleTheme,
        title: "Toggle Light / Dark Theme",
        category: "View",
        shortcut: "Alt+T",
    },
    SpotlightCommand {
        id: SpotlightCommandId::SortByAdded,
        title: "Sort by Added",
        category: "Library",
        shortcut: "s",
    },
    SpotlightCommand {
        id: SpotlightCommandId::SortByName,
        title: "Sort by Name",
        category: "Library",
        shortcut: "s",
    },
    SpotlightCommand {
        id: SpotlightCommandId::SortByRating,
        title: "Sort by Rating",
        category: "Library",
        shortcut: "s",
    },
    SpotlightCommand {
        id: SpotlightCommandId::SortByYear,
        title: "Sort by Year",
        category: "Library",
        shortcut: "s",
    },
    SpotlightCommand {
        id: SpotlightCommandId::ClearCompletedDownloads,
        title: "Clear Completed Downloads",
        category: "Downloads",
        shortcut: "C",
    },
    SpotlightCommand {
        id: SpotlightCommandId::OpenHelp,
        title: "Keyboard Shortcuts",
        category: "Help",
        shortcut: "?",
    },
    SpotlightCommand {
        id: SpotlightCommandId::RequestQuit,
        title: "Quit",
        category: "App",
        shortcut: "q",
    },
];

/// Fuzzy-filters and ranks Spotlight commands using `nucleo-matcher`.
#[must_use]
pub fn filter_commands(query: &str) -> Vec<MatchedCommand> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return COMMANDS
            .iter()
            .copied()
            .map(|command| MatchedCommand {
                command,
                score: 0,
                indices: Vec::new(),
            })
            .collect();
    }

    let mut matcher = Matcher::new(Config::DEFAULT);
    let pattern = Pattern::parse(trimmed, CaseMatching::Ignore, Normalization::Smart);
    let mut scratch = Vec::new();
    let mut results = Vec::new();

    for &command in COMMANDS {
        scratch.clear();
        let haystack = Utf32Str::new(command.title, &mut scratch);
        let mut indices = Vec::new();
        if let Some(score) = pattern.indices(haystack, &mut matcher, &mut indices) {
            indices.sort_unstable();
            indices.dedup();
            results.push(MatchedCommand {
                command,
                score,
                indices,
            });
        }
    }

    results.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.command.title.cmp(b.command.title))
    });
    results
}

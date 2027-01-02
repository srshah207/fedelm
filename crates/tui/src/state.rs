//! WHAT: Central TEA/MVU application state structs for the Ratatui interface.
//! WHY:  Holds all UI state in one predictable value so reducer and render stay pure.
//! FLOW: `AppState::new()` -> `reduce()` mutations -> `render()` snapshot.

use std::collections::{BTreeSet, HashMap, VecDeque};

use app_domain::download::{
    DownloadJobRecord, DownloadProgress, DownloadRequest, DownloadStatus, FfmpegCapabilities,
};
use app_domain::provider::{
    DiagnosticStage, DiagnosticStatus, DiagnosticStepUpdate, ProviderProfile, TestStatus,
};
use app_domain::subtitle::SubtitleSettings;
use app_domain::vod::{CatalogQuery, Category, Episode, MediaFile, Season, SortSpec, VodItem};
use ratatui_textarea::TextArea;
use throbber_widgets_tui::ThrobberState;
use tui_tree_widget::TreeState;
use uuid::Uuid;

use crate::action::{PendingDraftEffect, PendingSubtitleEffect};
pub use crate::download_options::{DownloadOptionField, DownloadOptionsState};
use crate::layout::Breakpoint;
use crate::layout_map::LayoutMap;
use crate::pane_resize::PaneResizeState;
use crate::poster_cache::PosterCache;
pub use crate::provider_form::{ProviderFormField, ProviderFormState, ProviderFormTab};
use crate::spotlight::{filter_commands, MatchedCommand};
use crate::subtitle_form::SubtitleSettingsFormState;
use crate::theme::{Theme, ThemeMode};

pub const TOAST_TTL_TICKS: u16 = 67; // ~4s at 60ms/tick
pub const MAX_VISIBLE_TOASTS: usize = 3;
pub const SPEED_HISTORY_CAP: usize = 60;
pub const QUALITY_PRESETS: [u32; 4] = [2160, 1080, 720, 480];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActiveTab {
    #[default]
    Library,
    Downloads,
    Providers,
}

impl ActiveTab {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Library => "Library",
            Self::Downloads => "Downloads",
            Self::Providers => "Providers",
        }
    }

    pub const ALL: [Self; 3] = [Self::Library, Self::Downloads, Self::Providers];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FocusPane {
    Sidebar,
    #[default]
    Main,
    Inspector,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KindFilter {
    #[default]
    All,
    Series,
    Movies,
}

impl KindFilter {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All VOD",
            Self::Series => "Series",
            Self::Movies => "Movies",
        }
    }

    pub const ALL: [Self; 3] = [Self::All, Self::Series, Self::Movies];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastLevel {
    Info,
    Success,
    Warning,
    Danger,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub id: u64,
    pub level: ToastLevel,
    pub message: String,
    pub remaining_ticks: u16,
}

#[derive(Debug, Clone)]
pub struct SpotlightState {
    pub input: TextArea<'static>,
    pub filtered: Vec<MatchedCommand>,
    pub selected: usize,
}

impl Default for SpotlightState {
    fn default() -> Self {
        let mut input = TextArea::default();
        input.set_placeholder_text("Type a command...");
        Self {
            input,
            filtered: filter_commands(""),
            selected: 0,
        }
    }
}

impl SpotlightState {
    #[must_use]
    pub fn query(&self) -> &str {
        self.input.lines().first().map_or("", String::as_str)
    }

    pub fn refresh(&mut self) {
        self.filtered = filter_commands(self.query());
        if self.filtered.is_empty() {
            self.selected = 0;
        } else if self.selected >= self.filtered.len() {
            self.selected = self.filtered.len() - 1;
        }
    }
}

#[derive(Debug)]
pub struct SeriesDrillDown {
    pub vod: VodItem,
    pub seasons: Vec<Season>,
    pub episodes_by_season: HashMap<String, Vec<Episode>>,
    pub files_by_episode: HashMap<String, Vec<MediaFile>>,
    pub selected_episode_ids: BTreeSet<String>,
    pub tree_state: TreeState<String>,
    pub is_loading: bool,
    pub last_error: Option<String>,
}

impl SeriesDrillDown {
    #[must_use]
    pub fn new(vod: VodItem) -> Self {
        Self {
            vod,
            seasons: Vec::new(),
            episodes_by_season: HashMap::new(),
            files_by_episode: HashMap::new(),
            selected_episode_ids: BTreeSet::new(),
            tree_state: TreeState::default(),
            is_loading: false,
            last_error: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TestConnectionModalState {
    pub label: String,
    pub steps: Vec<DiagnosticStepUpdate>,
    pub finished: bool,
    pub overall_status: Option<TestStatus>,
    pub summary: Option<String>,
}

impl TestConnectionModalState {
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        let steps = DiagnosticStage::ALL
            .into_iter()
            .map(|stage| DiagnosticStepUpdate {
                stage,
                status: DiagnosticStatus::Pending,
                latency_ms: None,
                detail: None,
            })
            .collect();
        Self {
            label: label.into(),
            steps,
            finished: false,
            overall_status: None,
            summary: None,
        }
    }

    pub fn apply_step(&mut self, update: DiagnosticStepUpdate) {
        if let Some(slot) = self.steps.iter_mut().find(|s| s.stage == update.stage) {
            *slot = update;
        }
    }

    #[must_use]
    pub fn failed_detail(&self) -> Option<&str> {
        self.steps
            .iter()
            .find(|s| s.status == DiagnosticStatus::Failed)
            .and_then(|s| s.detail.as_deref())
    }
}

#[derive(Debug, Clone)]
pub enum ModalState {
    Spotlight(Box<SpotlightState>),
    ProviderForm(Box<ProviderFormState>),
    TestConnection(Box<TestConnectionModalState>),
    DownloadOptions(Box<DownloadOptionsState>),
    SubtitleSettings(Box<SubtitleSettingsFormState>),
    ConfirmDeleteProvider { id: Uuid, name: String },
    ConfirmDiscardDownload { job_id: Uuid, title: String },
    ConfirmDeleteDownloads { ids: Vec<Uuid> },
    Help,
    QuitConfirm,
}

#[derive(Debug)]
pub struct LibraryState {
    pub categories: Vec<Category>,
    pub selected_category_idx: usize,
    pub kind_filter: KindFilter,
    pub search_input: TextArea<'static>,
    pub search_focused: bool,
    pub sort: SortSpec,
    pub items: Vec<VodItem>,
    pub total_items: u64,
    pub current_page: u32,
    pub has_more: bool,
    pub is_loading: bool,
    pub selected_row: usize,
    pub inspector_scroll: u16,
    pub drill_down: Option<SeriesDrillDown>,
}

impl Default for LibraryState {
    fn default() -> Self {
        Self {
            categories: Vec::new(),
            selected_category_idx: 0,
            kind_filter: KindFilter::All,
            search_input: single_line("Search VOD titles..."),
            search_focused: false,
            sort: SortSpec::default(),
            items: Vec::new(),
            total_items: 0,
            current_page: 1,
            has_more: false,
            is_loading: false,
            selected_row: 0,
            inspector_scroll: 0,
            drill_down: None,
        }
    }
}

impl LibraryState {
    #[must_use]
    pub fn search_query(&self) -> Option<String> {
        opt_text(&self.search_input)
    }

    #[must_use]
    pub fn build_query(&self, page: u32) -> CatalogQuery {
        let category_id = self
            .categories
            .get(self.selected_category_idx)
            .map_or_else(|| "*".to_owned(), |c| c.id.clone());
        CatalogQuery {
            search: self.search_query(),
            category_id,
            genre_id: "0".to_owned(),
            sort: self.sort,
            page,
            page_size: 50,
        }
    }

    #[must_use]
    pub fn selected_item(&self) -> Option<&VodItem> {
        self.drill_down
            .as_ref()
            .map(|d| &d.vod)
            .or_else(|| self.items.get(self.selected_row))
    }
}

#[derive(Debug, Default, Clone)]
pub struct DownloadsState {
    pub jobs: Vec<DownloadJobRecord>,
    pub live_progress: HashMap<Uuid, DownloadProgress>,
    pub speed_history: HashMap<Uuid, VecDeque<u64>>,
    pub selected_job_idx: usize,
    pub selected_job_ids: BTreeSet<Uuid>,
    pub scroll_offset: usize,
}

impl DownloadsState {
    pub fn record_speed_sample(&mut self, job_id: Uuid, speed_bytes_per_sec: u64) {
        let kib = speed_bytes_per_sec / 1024;
        let ring = self
            .speed_history
            .entry(job_id)
            .or_insert_with(|| VecDeque::with_capacity(SPEED_HISTORY_CAP));
        if ring.len() >= SPEED_HISTORY_CAP {
            ring.pop_front();
        }
        ring.push_back(kib);
    }

    #[must_use]
    pub fn peak_speed_bytes_per_sec(&self, job_id: &Uuid) -> u64 {
        self.speed_history
            .get(job_id)
            .and_then(|ring| ring.iter().copied().max())
            .unwrap_or(0)
            .saturating_mul(1024)
    }

    pub fn clear_job_metrics(&mut self, job_id: &Uuid) {
        self.live_progress.remove(job_id);
        self.speed_history.remove(job_id);
    }
    #[must_use]
    pub fn has_active_jobs(&self) -> bool {
        self.jobs.iter().any(|j| {
            matches!(
                j.status,
                DownloadStatus::Queued
                    | DownloadStatus::Downloading
                    | DownloadStatus::FetchingSubtitles
                    | DownloadStatus::Muxing
                    | DownloadStatus::Verifying
            )
        })
    }

    #[must_use]
    pub fn active_count(&self) -> usize {
        self.jobs
            .iter()
            .filter(|j| {
                matches!(
                    j.status,
                    DownloadStatus::Downloading
                        | DownloadStatus::FetchingSubtitles
                        | DownloadStatus::Muxing
                        | DownloadStatus::Verifying
                )
            })
            .count()
    }

    #[must_use]
    pub fn queued_count(&self) -> usize {
        self.jobs
            .iter()
            .filter(|j| j.status == DownloadStatus::Queued)
            .count()
    }

    #[must_use]
    pub fn paused_count(&self) -> usize {
        self.jobs
            .iter()
            .filter(|j| j.status == DownloadStatus::Paused)
            .count()
    }

    #[must_use]
    pub fn is_vod_verified(&self, vod_id: &str) -> bool {
        self.verified_job_for_vod(vod_id).is_some()
    }

    #[must_use]
    pub fn verified_job_for_vod(&self, vod_id: &str) -> Option<&DownloadJobRecord> {
        self.jobs.iter().find(|j| {
            j.vod_id == vod_id && j.status == DownloadStatus::Completed && j.output_path.is_file()
        })
    }
}

#[derive(Debug)]
pub struct AppState {
    pub theme: Theme,
    pub active_tab: ActiveTab,
    pub focus: FocusPane,
    pub breakpoint: Breakpoint,
    pub providers: Vec<ProviderProfile>,
    pub active_provider_id: Option<Uuid>,
    pub selected_provider_idx: usize,
    pub ffmpeg_caps: Option<FfmpegCapabilities>,
    pub library: LibraryState,
    pub downloads: DownloadsState,
    pub inspector_open: bool,
    pub modal: Option<ModalState>,
    pub toasts: Vec<Toast>,
    next_toast_id: u64,
    pub layout_map: LayoutMap,
    pub pane_resize: PaneResizeState,
    pub sidebar_scroll: usize,
    pub sidebar_max_scroll: usize,
    pub sidebar_auto_scroll: bool,
    pub last_area: ratatui::layout::Rect,
    pub poster_cache: PosterCache,
    pub throbber_state: ThrobberState,
    pub pending_drafts: VecDeque<PendingDraftEffect>,
    pub pending_downloads: VecDeque<Vec<DownloadRequest>>,
    pub pending_subtitles: VecDeque<PendingSubtitleEffect>,
    pub subtitle_settings: SubtitleSettings,
    pub available_update: Option<(String, String)>,
    pub os_hint: &'static str,
    pub request_seq: u64,
    pub tick_count: u64,
    pub should_quit: bool,
}

impl AppState {
    #[must_use]
    pub fn new(mode: ThemeMode) -> Self {
        Self {
            theme: Theme::from_mode(mode),
            active_tab: ActiveTab::Library,
            focus: FocusPane::Main,
            breakpoint: Breakpoint::Wide,
            providers: Vec::new(),
            active_provider_id: None,
            selected_provider_idx: 0,
            ffmpeg_caps: None,
            library: LibraryState::default(),
            downloads: DownloadsState::default(),
            inspector_open: true,
            modal: None,
            toasts: Vec::new(),
            next_toast_id: 1,
            layout_map: LayoutMap::default(),
            pane_resize: PaneResizeState::default(),
            sidebar_scroll: 0,
            sidebar_max_scroll: 0,
            sidebar_auto_scroll: false,
            last_area: ratatui::layout::Rect::new(0, 0, 140, 40),
            poster_cache: PosterCache::placeholder(),
            throbber_state: ThrobberState::default(),
            pending_drafts: VecDeque::new(),
            pending_downloads: VecDeque::new(),
            pending_subtitles: VecDeque::new(),
            subtitle_settings: SubtitleSettings::default(),
            available_update: None,
            os_hint: std::env::consts::OS,
            request_seq: 0,
            tick_count: 0,
            should_quit: false,
        }
    }

    #[must_use]
    pub fn active_provider(&self) -> Option<&ProviderProfile> {
        let id = self.active_provider_id?;
        self.providers.iter().find(|p| p.id == id)
    }

    pub fn push_toast(&mut self, level: ToastLevel, message: impl Into<String>) {
        if self.toasts.len() >= MAX_VISIBLE_TOASTS {
            self.toasts.remove(0);
        }
        let id = self.next_toast_id;
        self.next_toast_id = self.next_toast_id.saturating_add(1);
        self.toasts.push(Toast {
            id,
            level,
            message: message.into(),
            remaining_ticks: TOAST_TTL_TICKS,
        });
    }

    pub fn next_seq(&mut self) -> u64 {
        self.request_seq = self.request_seq.saturating_add(1);
        self.request_seq
    }
}

pub(crate) fn single_line(placeholder: &str) -> TextArea<'static> {
    let mut area = TextArea::default();
    area.set_placeholder_text(placeholder);
    area
}

#[must_use]
pub fn text_val<'a>(area: &'a TextArea<'a>) -> &'a str {
    area.lines().first().map_or("", String::as_str)
}

pub(crate) fn opt_text(area: &TextArea<'_>) -> Option<String> {
    let s = text_val(area).trim();
    if s.is_empty() {
        None
    } else {
        Some(s.to_owned())
    }
}

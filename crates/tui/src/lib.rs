//! WHAT: Apple-native-feel Ratatui terminal UI using TEA/MVU architecture.
//! WHY:  Separates rendering and event handling cleanly from application services.
//! FLOW: Terminal events -> Actions -> State updates & Effects -> Ratatui frames.

pub mod action;
pub mod backend;
pub mod components;
pub mod download_options;
pub mod input_adapter;
pub mod layout;
pub mod layout_map;
pub mod pane_resize;
pub mod poster_cache;
pub mod provider_form;
pub mod reducer;
pub mod reducer_downloads;
pub mod reducer_library;
pub mod reducer_providers;
pub mod reducer_subtitles;
pub mod runtime;
pub mod spotlight;
pub mod state;
pub mod subtitle_form;
pub mod svg_export;
pub mod theme;

pub use backend::AppBackend;
pub use components::render;
pub use reducer::reduce;
pub use runtime::run;
pub use state::AppState;
pub use theme::{Theme, ThemeMode};

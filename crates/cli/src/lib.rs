//! WHAT: Library surface exposing `fedelm` CLI runner, logging, and TUI backend adapter.
//! WHY:  Enables in-process `wiremock` integration testing alongside the thin binary root.
//! FLOW: `main.rs` / `tests/` -> `logging`, `tui_backend`, `headless_args`, `headless`.

pub mod demo_backend;
pub mod headless;
pub mod headless_args;
pub mod logging;
pub mod tui_backend;
pub mod uninstall;

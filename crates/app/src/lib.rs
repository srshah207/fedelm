//! WHAT: Application use cases (`provider_service`, `connection_tester`, `catalog_service`, `download_manager`).
//! WHY:  Shares identical logic between TUI and headless CLI via domain ports only.
//! FLOW: UI/CLI commands -> Orchestrated port calls -> Domain results/events.

pub mod catalog_service;
pub mod connection_tester;
pub mod download_manager;
pub mod provider_service;
pub mod subtitle_service;

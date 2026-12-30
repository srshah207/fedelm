//! WHAT: Mode-aware `tracing` initialization (non-blocking rolling file for TUI, stderr for CLI).
//! WHY:  Prevents stdout/stderr logs from corrupting raw-mode terminal UI rendering.
//! FLOW: TUI -> daily `fedelm.log` (max 7 files); Headless CLI -> `stderr` (`warn`/`info`/`debug`).

use app_domain::brand;
use app_domain::error::DomainError;
use app_infra::paths;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::EnvFilter;

/// Initializes non-blocking daily rolling file logging for TUI mode (zero stdout/stderr output).
pub fn init_tui_logging() -> Result<WorkerGuard, DomainError> {
    let dir = paths::log_dir()?;
    let prefix = brand::APP_SLUG;
    let appender = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix(prefix)
        .filename_suffix("log")
        .max_log_files(7)
        .build(&dir)
        .map_err(|e| DomainError::Storage(format!("rolling log init failed: {e}")))?;
    let (writer, guard) = tracing_appender::non_blocking(appender);
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_writer(writer)
        .with_ansi(false)
        .with_env_filter(filter)
        .try_init();
    Ok(guard)
}

/// Initializes `stderr` logging for headless CLI commands (`warn` default, `-v` info, `-vv` debug).
pub fn init_cli_logging(verbosity: u8) {
    let level = match verbosity {
        0 => "warn",
        1 => "info",
        _ => "debug",
    };
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(level));
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(filter)
        .try_init();
}

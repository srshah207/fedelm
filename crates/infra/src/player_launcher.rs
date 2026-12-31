//! WHAT: Cross-OS detached external media player detector and launcher (`vlc`, `mpv`, `iina`, default).
//! WHY:  Reuses `which` and pure `app_domain::player` plans without shell interpolation or blocking TUI.
//! FLOW: Target + optional media headers -> `validate_play_target` -> `detect_player` -> `Command::spawn`.

use std::path::PathBuf;
use std::process::{Command, Stdio};

use app_domain::error::DomainError;
use app_domain::player::{build_player_plan_with_subs, validate_play_target, PlayerKind};

/// Detects the best installed media player (`vlc` -> `mpv` -> `iina` -> system default).
#[must_use]
pub fn detect_player() -> (PlayerKind, Option<PathBuf>) {
    if let Ok(path) = which::which("vlc") {
        return (PlayerKind::Vlc, Some(path));
    }
    if let Some(path) = windows_vlc_fallback() {
        return (PlayerKind::Vlc, Some(path));
    }
    if let Ok(path) = which::which("mpv") {
        return (PlayerKind::Mpv, Some(path));
    }
    #[cfg(target_os = "macos")]
    if std::path::Path::new("/Applications/IINA.app").exists() {
        return (PlayerKind::Iina, None);
    }
    (PlayerKind::SystemDefault, None)
}

/// Spawns a local file or live HTTP(S) stream detached in the detected external player.
pub fn launch_media(
    target: &str,
    user_agent: Option<&str>,
    referer: Option<&str>,
) -> Result<PlayerKind, DomainError> {
    launch_media_with_subs(target, user_agent, referer, &[])
}

/// Spawns a local file or live stream detached with optional external subtitle tracks.
pub fn launch_media_with_subs(
    target: &str,
    user_agent: Option<&str>,
    referer: Option<&str>,
    subtitle_paths: &[PathBuf],
) -> Result<PlayerKind, DomainError> {
    validate_play_target(target)?;
    let (kind, resolved_bin) = detect_player();
    let plan = build_player_plan_with_subs(
        kind,
        target,
        user_agent,
        referer,
        subtitle_paths,
        std::env::consts::OS,
    );
    let mut cmd = match resolved_bin {
        Some(path) => Command::new(path),
        None => Command::new(&plan.program),
    };
    cmd.args(&plan.args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            DomainError::ExternalToolMissing(format!("failed to launch {}: {e}", kind.label()))
        })?;
    Ok(kind)
}

#[cfg(windows)]
fn windows_vlc_fallback() -> Option<PathBuf> {
    let candidates = [
        r"C:\Program Files\VideoLAN\VLC\vlc.exe",
        r"C:\Program Files (x86)\VideoLAN\VLC\vlc.exe",
    ];
    candidates
        .into_iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
}

#[cfg(not(windows))]
fn windows_vlc_fallback() -> Option<PathBuf> {
    None
}

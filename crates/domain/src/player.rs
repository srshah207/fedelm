//! WHAT: Pure cross-OS external media player command planning and target validation.
//! WHY:  Keeps VLC/MPV/IINA/OS-default argv construction shell-free and unit-testable with zero IO.
//! FLOW: Target (URL or file path) -> `validate_play_target` -> `build_player_plan` -> `PlayerPlan`.

use std::path::PathBuf;

use url::Url;

use crate::error::DomainError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerKind {
    Vlc,
    Mpv,
    Iina,
    SystemDefault,
}

impl PlayerKind {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Vlc => "VLC",
            Self::Mpv => "MPV",
            Self::Iina => "IINA",
            Self::SystemDefault => "System Player",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerPlan {
    pub program: String,
    pub args: Vec<String>,
}

/// Validates that a playback target is either an `http`/`https` URL or a clean local path.
pub fn validate_play_target(target: &str) -> Result<(), DomainError> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return Err(DomainError::InvalidMediaUrl("empty play target".to_owned()));
    }
    if trimmed.contains(['\0', '\r', '\n']) {
        return Err(DomainError::InvalidMediaUrl(
            "play target contains control characters".to_owned(),
        ));
    }
    // Accept Windows drive paths like `D:\Movies\Film.mp4` before URL scheme parsing.
    if is_windows_drive_path(trimmed) {
        return Ok(());
    }
    if let Ok(parsed) = Url::parse(trimmed) {
        return match parsed.scheme() {
            "http" | "https" => Ok(()),
            other => Err(DomainError::InvalidMediaUrl(format!(
                "disallowed playback scheme: {other}"
            ))),
        };
    }
    Ok(())
}

/// Builds a shell-free argv plan, attaching media-only headers strictly for HTTP(S) URLs.
#[must_use]
pub fn build_player_plan(
    player: PlayerKind,
    target: &str,
    user_agent: Option<&str>,
    referer: Option<&str>,
    os: &str,
) -> PlayerPlan {
    build_player_plan_with_subs(player, target, user_agent, referer, &[], os)
}

/// Builds a shell-free argv plan attaching optional local subtitle tracks for supported players.
#[must_use]
pub fn build_player_plan_with_subs(
    player: PlayerKind,
    target: &str,
    user_agent: Option<&str>,
    referer: Option<&str>,
    subtitle_paths: &[PathBuf],
    os: &str,
) -> PlayerPlan {
    let is_http = is_http_url(target);
    match player {
        PlayerKind::Vlc => {
            let mut args = Vec::new();
            if is_http {
                if let Some(ua) = user_agent.filter(|s| !s.trim().is_empty()) {
                    args.push(format!("--http-user-agent={}", ua.trim()));
                }
                if let Some(rf) = referer.filter(|s| !s.trim().is_empty()) {
                    args.push(format!("--http-referrer={}", rf.trim()));
                }
            }
            if let Some((first, rest)) = subtitle_paths.split_first() {
                args.push(format!("--sub-file={}", first.display()));
                let slave_urls: Vec<String> = rest
                    .iter()
                    .filter_map(|p| Url::from_file_path(p).ok().map(String::from))
                    .collect();
                if !slave_urls.is_empty() {
                    args.push(format!("--input-slave={}", slave_urls.join("#")));
                }
            }
            args.push(target.to_owned());
            PlayerPlan {
                program: "vlc".to_owned(),
                args,
            }
        }
        PlayerKind::Mpv => {
            let mut args = Vec::new();
            if is_http {
                if let Some(ua) = user_agent.filter(|s| !s.trim().is_empty()) {
                    args.push(format!("--user-agent={}", ua.trim()));
                }
                if let Some(rf) = referer.filter(|s| !s.trim().is_empty()) {
                    args.push(format!("--referrer={}", rf.trim()));
                }
            }
            for sub in subtitle_paths {
                args.push(format!("--sub-file={}", sub.display()));
            }
            args.push(target.to_owned());
            PlayerPlan {
                program: "mpv".to_owned(),
                args,
            }
        }
        PlayerKind::Iina => {
            let mut args = vec!["-a".to_owned(), "IINA".to_owned(), target.to_owned()];
            if !subtitle_paths.is_empty() {
                let joined = subtitle_paths
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join(":");
                args.push("--args".to_owned());
                args.push(format!("--mpv-sub-files={joined}"));
            }
            PlayerPlan {
                program: "open".to_owned(),
                args,
            }
        }
        PlayerKind::SystemDefault => system_default_plan(target, os),
    }
}

fn system_default_plan(target: &str, os: &str) -> PlayerPlan {
    // WHY: `explorer.exe` avoids `cmd /c start` splitting URLs on `&` query separators on Windows.
    let program = match os {
        "windows" => "explorer.exe",
        "macos" => "open",
        _ => "xdg-open",
    };
    PlayerPlan {
        program: program.to_owned(),
        args: vec![target.to_owned()],
    }
}

fn is_http_url(target: &str) -> bool {
    Url::parse(target.trim()).is_ok_and(|u| matches!(u.scheme(), "http" | "https"))
}

fn is_windows_drive_path(target: &str) -> bool {
    let bytes = target.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

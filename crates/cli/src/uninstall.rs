//! WHAT: Clean, install-source-aware uninstaller (`fedelm uninstall [--purge] [--yes]`).
//! WHY:  Removes PATH entries, Windows `App Paths`/`Uninstall` keys, and the binary without `unsafe`.
//! FLOW: Detect install manager -> Confirm -> Clean OS integration / optional purge -> Self-delete.

use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;
use std::sync::Arc;

use app_domain::error::DomainError;
use app_domain::ports::{ProviderStorePort, SecretStorePort};
use app_domain::update::{detect_install_method, InstallMethod};
use app_infra::paths::AppPaths;

use crate::headless_args::UninstallArgs;

/// Returns the native uninstall command for package-managed installations.
#[must_use]
pub const fn uninstall_command_for(method: InstallMethod) -> &'static str {
    match method {
        InstallMethod::Homebrew => "brew uninstall fedelm",
        InstallMethod::WinGet => "winget uninstall srshah207.Fedelm",
        InstallMethod::Scoop => "scoop uninstall fedelm",
        InstallMethod::Cargo => "cargo uninstall app-cli",
        InstallMethod::Standalone | InstallMethod::CargoDist => "fedelm uninstall",
    }
}

/// Removes `target_dir` from a delimiter-separated PATH string without expanding `%VAR%` entries.
#[must_use]
pub fn remove_dir_from_path_env(
    raw_path: &str,
    target_dir: &str,
    sep: char,
    case_insensitive: bool,
) -> (String, bool) {
    let norm = |s: &str| {
        let trimmed = s.trim_end_matches(['/', '\\']);
        if case_insensitive {
            trimmed.to_ascii_lowercase()
        } else {
            trimmed.to_owned()
        }
    };
    let needle = norm(target_dir);
    let mut kept = Vec::new();
    let mut changed = false;
    for part in raw_path.split(sep).filter(|p| !p.is_empty()) {
        if norm(part) == needle {
            changed = true;
        } else {
            kept.push(part);
        }
    }
    (kept.join(&sep.to_string()), changed)
}

/// Removes the `# Added by Fedelm installer` line pair from a Unix shell rc file.
#[must_use]
pub fn strip_fedelm_rc_block(content: &str) -> (String, bool) {
    let mut out = Vec::new();
    let mut skip_next = false;
    let mut changed = false;
    for line in content.lines() {
        if skip_next {
            skip_next = false;
            continue;
        }
        if line.trim() == "# Added by Fedelm installer" {
            changed = true;
            skip_next = true;
            continue;
        }
        out.push(line);
    }
    let mut joined = out.join("\n");
    if content.ends_with('\n') && !joined.is_empty() {
        joined.push('\n');
    }
    (joined, changed)
}

pub async fn handle_uninstall(
    args: UninstallArgs,
    store: &Arc<dyn ProviderStorePort>,
    secrets: &Arc<dyn SecretStorePort>,
    stdin: &mut impl BufRead,
    stdout: &mut (impl Write + Send),
) -> Result<i32, DomainError> {
    let exe_path = std::env::current_exe()
        .map_err(|e| DomainError::Update(format!("cannot locate current executable: {e}")))?;
    let receipt = exe_path
        .parent()
        .is_some_and(|dir| dir.join("fedelm-receipt.json").exists());
    let method = detect_install_method(&exe_path, receipt);

    if method.is_package_managed() {
        writeln!(
            stdout,
            "Fedelm is managed by {}. Uninstall with:\n  {}",
            method.as_str(),
            uninstall_command_for(method)
        )
        .map_err(|e| DomainError::Storage(e.to_string()))?;
        return Ok(0);
    }

    if !args.yes {
        if !std::io::stdin().is_terminal() {
            return Err(DomainError::InvalidProviderSetting(
                "pass --yes when running fedelm uninstall non-interactively".to_owned(),
            ));
        }
        let prompt = if args.purge {
            "Uninstall Fedelm AND delete saved DB, logs, and OS keyring credentials? [y/N]: "
        } else {
            "Uninstall Fedelm (saved data and credentials will be kept)? [y/N]: "
        };
        write!(stdout, "{prompt}").map_err(|e| DomainError::Storage(e.to_string()))?;
        stdout
            .flush()
            .map_err(|e| DomainError::Storage(e.to_string()))?;
        let mut answer = String::new();
        let _ = stdin.read_line(&mut answer);
        if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            writeln!(stdout, "Uninstall cancelled.")
                .map_err(|e| DomainError::Storage(e.to_string()))?;
            return Ok(0);
        }
    }

    if args.purge {
        purge_user_data(store, secrets).await?;
    } else if let Ok(paths) = AppPaths::resolve() {
        let _ = writeln!(
            stdout,
            "Kept user data at {} (pass --purge to remove).",
            paths.data_local_dir().display()
        );
    }

    if let Some(bin_dir) = exe_path.parent() {
        cleanup_os_integration(bin_dir);
    }

    app_infra::updater::delete_current_exe()?;
    writeln!(stdout, "Fedelm uninstalled.").map_err(|e| DomainError::Storage(e.to_string()))?;
    Ok(0)
}

async fn purge_user_data(
    store: &Arc<dyn ProviderStorePort>,
    secrets: &Arc<dyn SecretStorePort>,
) -> Result<(), DomainError> {
    if let Ok(list) = store.list_providers().await {
        for provider in list {
            let _ = secrets.delete_all_for_provider(provider.id).await;
        }
    }
    let _ = secrets
        .delete_integration_secret("opensubtitles", "api_key")
        .await;
    let _ = secrets
        .delete_integration_secret("opensubtitles", "password")
        .await;

    if let Ok(paths) = AppPaths::resolve() {
        let db = paths.db_path();
        for suffix in ["", "-wal", "-shm"] {
            let p = format!("{}{suffix}", db.display());
            let _ = std::fs::remove_file(p);
        }
        let _ = std::fs::remove_dir_all(paths.log_dir());
    }
    Ok(())
}

#[cfg(windows)]
fn cleanup_os_integration(bin_dir: &Path) {
    let dir_str = bin_dir.to_string_lossy().replace('\'', "''");
    let script = format!(
        "$target = '{dir_str}'.TrimEnd('\\'); \
         $ek = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true); \
         if ($null -ne $ek) {{ \
           $raw = [string]$ek.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames); \
           $parts = @($raw -split ';' | Where-Object {{ $_ -ne '' -and -not $_.TrimEnd('\\').Equals($target, [System.StringComparison]::OrdinalIgnoreCase) }}); \
           $ek.SetValue('Path', ($parts -join ';'), [Microsoft.Win32.RegistryValueKind]::ExpandString); \
           $ek.Dispose(); \
         }} \
         [Microsoft.Win32.Registry]::CurrentUser.DeleteSubKeyTree('Software\\Microsoft\\Windows\\CurrentVersion\\App Paths\\fedelm.exe', $false); \
         [Microsoft.Win32.Registry]::CurrentUser.DeleteSubKeyTree('Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Fedelm', $false);"
    );
    let _ = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .status();
}

#[cfg(unix)]
fn cleanup_os_integration(bin_dir: &Path) {
    let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) else {
        return;
    };
    for rel in [".zshrc", ".bashrc", ".profile", ".config/fish/config.fish"] {
        let rc = home.join(rel);
        if let Ok(text) = std::fs::read_to_string(&rc) {
            let (updated, changed) = strip_fedelm_rc_block(&text);
            if changed {
                let _ = std::fs::write(&rc, updated);
            }
        }
    }
    let symlink = Path::new("/usr/local/bin/fedelm");
    if let Ok(target) = std::fs::read_link(symlink) {
        if target.parent() == Some(bin_dir) {
            let _ = std::fs::remove_file(symlink);
        }
    }
}

#[cfg(not(any(windows, unix)))]
fn cleanup_os_integration(_bin_dir: &Path) {}

//! WHAT: Pure unit tests for `fedelm uninstall` path stripping, RC cleanup, and hidden `--demo`.
//! WHY:  Guarantees uninstall preserves unrelated PATH entries and hides `--demo` from `--help`.
//! FLOW: Inputs -> `app_cli::uninstall::*` + `Cli::try_parse_from` -> Assertions.

use std::process::Command;

use app_cli::headless_args::Cli;
use app_cli::uninstall::{remove_dir_from_path_env, strip_fedelm_rc_block, uninstall_command_for};
use app_domain::update::InstallMethod;
use clap::Parser;

#[test]
fn removes_target_dir_preserving_expandable_entries_and_case_rules() {
    let raw_win = r"%USERPROFILE%\bin;C:\Users\Demo\AppData\Local\Programs\fedelm\bin\;C:\Tools";
    let (cleaned_win, changed_win) = remove_dir_from_path_env(
        raw_win,
        r"c:\users\demo\appdata\local\programs\fedelm\bin",
        ';',
        true,
    );
    assert!(changed_win);
    assert_eq!(cleaned_win, r"%USERPROFILE%\bin;C:\Tools");

    let (unchanged, changed_none) =
        remove_dir_from_path_env(cleaned_win.as_str(), r"C:\Missing\bin", ';', true);
    assert!(!changed_none);
    assert_eq!(unchanged, cleaned_win);

    let raw_unix = "/usr/bin:/home/demo/.local/bin:/opt/bin";
    let (cleaned_unix, changed_unix) =
        remove_dir_from_path_env(raw_unix, "/home/demo/.local/bin", ':', false);
    assert!(changed_unix);
    assert_eq!(cleaned_unix, "/usr/bin:/opt/bin");
}

#[test]
fn strips_only_fedelm_marker_block_from_unix_shell_rc() {
    let rc = "export EDITOR=vim\n\n# Added by Fedelm installer\nexport PATH=\"/home/u/.local/bin:$PATH\"\n\nexport PAGER=less\n";
    let (stripped, changed) = strip_fedelm_rc_block(rc);
    assert!(changed);
    assert!(stripped.contains("export EDITOR=vim"));
    assert!(stripped.contains("export PAGER=less"));
    assert!(!stripped.contains("Added by Fedelm installer"));
    assert!(!stripped.contains(".local/bin"));
}

#[test]
fn uninstall_commands_and_clap_help_hide_demo() {
    assert_eq!(
        uninstall_command_for(InstallMethod::Homebrew),
        "brew uninstall fedelm"
    );
    assert_eq!(
        uninstall_command_for(InstallMethod::Scoop),
        "scoop uninstall fedelm"
    );
    assert!(Cli::try_parse_from(["fedelm", "uninstall", "--purge", "--yes"]).is_ok());

    let bin = env!("CARGO_BIN_EXE_fedelm");
    let help = Command::new(bin)
        .arg("--help")
        .output()
        .expect("run --help");
    assert!(help.status.success());
    let text = String::from_utf8(help.stdout).expect("utf8");
    assert!(
        !text.contains("--demo"),
        "--demo must be hidden from --help:\n{text}"
    );
    assert!(text.contains("update"));
    assert!(text.contains("uninstall"));

    let uhelp = Command::new(bin)
        .args(["uninstall", "--help"])
        .output()
        .expect("run uninstall --help");
    assert!(uhelp.status.success());
}

//! WHAT: Pure unit tests for `SemVer` comparison, install detection, SHA-256 parsing, and SSRF guards.
//! WHY:  Ensures auto-updater never overwrites managed installs or accepts untrusted release URLs.
//! FLOW: Inputs -> `app_domain::update::*` -> Exact expected behavior.

use std::path::Path;

use app_domain::update::{
    detect_install_method, is_newer_version, parse_sha256_manifest, validate_release_asset_url,
    InstallMethod, ReleaseAssetPlan,
};
use rstest::rstest;

#[rstest]
#[case("0.2.0", "v0.3.0", true)]
#[case("0.2.0", "0.2.1", true)]
#[case("0.2.0", "v0.2.0", false)]
#[case("0.3.0", "v0.2.9", false)]
#[case("0.2.0", "v0.3.0-rc.1", false)]
#[case("0.3.0-rc.1", "v0.3.0-rc.2", true)]
#[case("0.3.0-rc.1", "v0.3.0", true)]
fn semver_comparison_handles_tags_and_prereleases(
    #[case] current: &str,
    #[case] latest: &str,
    #[case] expected: bool,
) {
    assert_eq!(
        is_newer_version(current, latest).expect("valid semver"),
        expected
    );
}

#[rstest]
#[case(
    "/opt/homebrew/Cellar/fedelm/0.2.0/bin/fedelm",
    false,
    InstallMethod::Homebrew
)]
#[case(
    "/home/linuxbrew/.linuxbrew/bin/fedelm",
    false,
    InstallMethod::Homebrew
)]
#[case(
    r"C:\Users\demo\AppData\Local\Microsoft\WinGet\Packages\fedelm.exe",
    false,
    InstallMethod::WinGet
)]
#[case(
    r"C:\Users\demo\AppData\Local\Microsoft\WindowsApps\fedelm.exe",
    false,
    InstallMethod::WinGet
)]
#[case(
    r"C:\Users\demo\scoop\apps\fedelm\current\fedelm.exe",
    false,
    InstallMethod::Scoop
)]
#[case(r"C:\Users\demo\scoop\shims\fedelm.exe", false, InstallMethod::Scoop)]
#[case("/home/demo/.cargo/bin/fedelm", false, InstallMethod::Cargo)]
#[case(r"C:\Users\demo\.cargo\bin\fedelm.exe", false, InstallMethod::Cargo)]
#[case("/usr/local/bin/fedelm", true, InstallMethod::CargoDist)]
#[case(r"D:\Tools\fedelm.exe", false, InstallMethod::Standalone)]
fn detects_install_source_accurately(
    #[case] raw_path: &str,
    #[case] has_receipt: bool,
    #[case] expected: InstallMethod,
) {
    assert_eq!(
        detect_install_method(Path::new(raw_path), has_receipt),
        expected
    );
}

#[test]
fn parses_sha256_manifest_formats_and_rejects_bad_entries() {
    let hex_digest = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    let expected = [
        0xe3, 0xb0, 0xc4, 0x42, 0x98, 0xfc, 0x1c, 0x14, 0x9a, 0xfb, 0xf4, 0xc8, 0x99, 0x6f, 0xb9,
        0x24, 0x27, 0xae, 0x41, 0xe4, 0x64, 0x9b, 0x93, 0x4c, 0xa4, 0x95, 0x99, 0x1b, 0x78, 0x52,
        0xb8, 0x55,
    ];
    let multi = format!(
        "0000000000000000000000000000000000000000000000000000000000000000  other.tar.gz\n{hex_digest}  fedelm-v0.3.0-x86_64-pc-windows-msvc.zip\n"
    );
    assert_eq!(
        parse_sha256_manifest(&multi, "fedelm-v0.3.0-x86_64-pc-windows-msvc.zip")
            .expect("matched line"),
        expected
    );
    assert_eq!(
        parse_sha256_manifest(hex_digest, "fedelm-v0.3.0-x86_64-pc-windows-msvc.zip")
            .expect("bare hex"),
        expected
    );
    assert!(parse_sha256_manifest(&multi, "missing.zip").is_err());
    assert!(parse_sha256_manifest("not-hex  fedelm.zip", "fedelm.zip").is_err());
}

#[test]
fn validates_release_asset_urls_and_builds_archive_names() {
    assert!(validate_release_asset_url(
        "https://github.com/srshah207/fedelm/releases/download/v0.3.0/fedelm-x86_64-pc-windows-msvc.zip",
        false
    )
    .is_ok());
    assert!(validate_release_asset_url(
        "https://objects.githubusercontent.com/github-production-release-asset/12345",
        false
    )
    .is_ok());
    assert!(validate_release_asset_url(
        "https://release-assets.githubusercontent.com/asset/abc",
        false
    )
    .is_ok());
    assert!(validate_release_asset_url("http://github.com/a/b.zip", false).is_err());
    assert!(validate_release_asset_url("https://evil.example.com/fedelm.zip", false).is_err());
    assert!(validate_release_asset_url("http://127.0.0.1:8080/fedelm.zip", true).is_ok());

    let win = ReleaseAssetPlan::for_target("x86_64-pc-windows-msvc", "v0.3.0");
    assert_eq!(win.archive_name, "fedelm-v0.3.0-x86_64-pc-windows-msvc.zip");
    assert_eq!(win.binary_name, "fedelm.exe");
    let mac = ReleaseAssetPlan::for_target("aarch64-apple-darwin", "v0.3.0");
    assert_eq!(
        mac.archive_name,
        "fedelm-v0.3.0-aarch64-apple-darwin.tar.gz"
    );
    assert_eq!(mac.binary_name, "fedelm");
}

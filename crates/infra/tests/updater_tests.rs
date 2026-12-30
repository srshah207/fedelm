//! WHAT: `wiremock` integration tests for `ReleaseUpdater` metadata check, SHA-256 verification, and safe extraction.
//! WHY:  Guarantees tampered archives abort before unpacking and zip-slip/path-traversal entries are rejected.
//! FLOW: Mock GitHub Release API + assets -> `ReleaseUpdater` -> Assertions on errors and extracted bytes.

use std::io::Write;

use app_domain::error::DomainError;
use app_domain::update::ReleaseAssetPlan;
use app_infra::updater::ReleaseUpdater;
use serde_json::json;
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex::encode(digest)
}

#[cfg(windows)]
fn build_archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        let opts = zip::write::SimpleFileOptions::default();
        for (name, data) in entries {
            writer.start_file(*name, opts).expect("start zip entry");
            writer.write_all(data).expect("write zip entry");
        }
        writer.finish().expect("finish zip");
    }
    cursor.into_inner()
}

#[cfg(unix)]
fn build_archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut buf = Vec::new();
    {
        let mut enc = flate2::write::GzEncoder::new(&mut buf, flate2::Compression::default());
        for (name, data) in entries {
            // Write raw GNU headers so traversal names like `../evil.exe` can be tested directly.
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Regular);
            let name_bytes = name.as_bytes();
            let gnu = header.as_gnu_mut().expect("gnu tar header");
            gnu.name[..name_bytes.len()].copy_from_slice(name_bytes);
            header.set_size(data.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            enc.write_all(header.as_bytes()).expect("write tar header");
            enc.write_all(data).expect("write tar data");
            let rem = data.len() % 512;
            if rem != 0 {
                enc.write_all(&vec![0u8; 512 - rem]).expect("write tar pad");
            }
        }
        enc.write_all(&[0u8; 1024]).expect("write tar trailer");
        enc.finish().expect("finish gz");
    }
    buf
}

fn target_triple() -> &'static str {
    if cfg!(windows) {
        "x86_64-pc-windows-msvc"
    } else if cfg!(target_os = "macos") {
        "aarch64-apple-darwin"
    } else {
        "x86_64-unknown-linux-gnu"
    }
}

#[tokio::test]
async fn check_latest_release_parses_github_release_and_assets() {
    let srv = MockServer::start().await;
    let plan = ReleaseAssetPlan::for_target(target_triple(), "v0.3.0");
    let archive_url = format!("{}/releases/{}", srv.uri(), plan.archive_name);
    let sha_url = format!("{}/releases/{}", srv.uri(), plan.checksum_name);

    Mock::given(method("GET"))
        .and(path("/repos/srshah207/fedelm/releases/latest"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tag_name": "v0.3.0",
            "html_url": format!("{}/releases/tag/v0.3.0", srv.uri()),
            "prerelease": false,
            "assets": [
                { "name": plan.archive_name, "browser_download_url": archive_url },
                { "name": plan.checksum_name, "browser_download_url": sha_url }
            ]
        })))
        .mount(&srv)
        .await;

    let updater = ReleaseUpdater::for_test(&srv.uri()).expect("test updater");
    let info = updater
        .check_latest_release("srshah207/fedelm", "0.2.0", target_triple())
        .await
        .expect("release info");

    assert!(info.update_available);
    assert_eq!(info.latest_version, "0.3.0");
    assert_eq!(info.archive_url.as_deref(), Some(archive_url.as_str()));
    assert_eq!(info.checksum_url.as_deref(), Some(sha_url.as_str()));
}

#[tokio::test]
async fn download_update_rejects_tampered_sha256_before_extraction() {
    let srv = MockServer::start().await;
    let tmp = TempDir::new().expect("temp dir");
    let plan = ReleaseAssetPlan::for_target(target_triple(), "v0.3.0");
    let good = build_archive(&[(plan.binary_name.as_str(), b"FAKE_NEW_BIN")]);
    let mut tampered = good.clone();
    tampered.push(0xAA);
    let good_sha = format!("{}  {}\n", sha256_hex(&good), plan.archive_name);

    Mock::given(method("GET"))
        .and(path(format!("/dl/{}", plan.archive_name)))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(tampered))
        .mount(&srv)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/dl/{}", plan.checksum_name)))
        .respond_with(ResponseTemplate::new(200).set_body_string(good_sha))
        .mount(&srv)
        .await;

    let updater = ReleaseUpdater::for_test(&srv.uri()).expect("test updater");
    let err = updater
        .download_and_extract_to_temp(
            &format!("{}/dl/{}", srv.uri(), plan.archive_name),
            &format!("{}/dl/{}", srv.uri(), plan.checksum_name),
            &plan,
            tmp.path(),
        )
        .await
        .expect_err("tampered digest must fail");

    assert!(
        matches!(err, DomainError::ChecksumMismatch(_)),
        "expected ChecksumMismatch, got {err:?}"
    );
}

#[tokio::test]
async fn download_update_verifies_sha256_and_extracts_binary_safely() {
    let srv = MockServer::start().await;
    let tmp = TempDir::new().expect("temp dir");
    let plan = ReleaseAssetPlan::for_target(target_triple(), "v0.3.0");
    let payload = b"VERIFIED_FEDELM_BINARY_PAYLOAD";
    let entry_path = format!("fedelm-v0.3.0-{}/{}", target_triple(), plan.binary_name);
    let archive = build_archive(&[("../evil.exe", b"BAD"), (&entry_path, payload)]);
    let sha_txt = format!("{}  {}\n", sha256_hex(&archive), plan.archive_name);

    Mock::given(method("GET"))
        .and(path(format!("/dl/{}", plan.archive_name)))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(archive))
        .mount(&srv)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/dl/{}", plan.checksum_name)))
        .respond_with(ResponseTemplate::new(200).set_body_string(sha_txt))
        .mount(&srv)
        .await;

    let updater = ReleaseUpdater::for_test(&srv.uri()).expect("test updater");
    let extracted = updater
        .download_and_extract_to_temp(
            &format!("{}/dl/{}", srv.uri(), plan.archive_name),
            &format!("{}/dl/{}", srv.uri(), plan.checksum_name),
            &plan,
            tmp.path(),
        )
        .await
        .expect("verified extraction succeeds");

    assert_eq!(std::fs::read(&extracted).expect("read extracted"), payload);
    assert!(!tmp.path().join("evil.exe").exists());
}

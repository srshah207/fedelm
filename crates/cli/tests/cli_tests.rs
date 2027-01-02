//! WHAT: Parser, security, in-process `wiremock`, and binary smoke tests for `fedelm` CLI.
//! WHY:  Guarantees secret argv flags are rejected and device-identity flows work end-to-end.
//! FLOW: `Cli::try_parse_from` + `headless::run_with_deps` + `CARGO_BIN_EXE_fedelm` checks.

use std::io::Cursor;
use std::process::Command;
use std::sync::Arc;

use app_cli::headless::run_with_deps;
use app_cli::headless_args::Cli;
use app_domain::ports::{DownloadHistoryStorePort, ProviderStorePort, SecretStorePort};
use app_infra::ffmpeg_muxer::FfmpegMuxer;
use app_infra::secret_store::MemorySecretStore;
use app_infra::sqlite_store::SqliteProviderStore;
use clap::Parser;
use serde_json::{json, Value};
use tempfile::TempDir;
use wiremock::matchers::query_param;
use wiremock::{Mock, MockServer, ResponseTemplate};

#[test]
fn clap_accepts_subcommands_and_device_identity_flags() {
    let parsed = Cli::try_parse_from([
        "fedelm",
        "--memory-secrets",
        "-vv",
        "providers",
        "add",
        "--name",
        "Living Room",
        "--url",
        "https://portal.example.test/server/load.php",
        "--preset",
        "mag254",
        "--stb-type",
        "MAG254",
        "--user-agent",
        "CustomUA/1.0",
        "--x-user-agent",
        "Model: MAG254",
        "--media-user-agent",
        "KSPlayer/2",
        "--firmware-ver",
        "FW-254",
        "--hw-version",
        "HW-1",
        "--hw-version-2",
        "HW-2",
        "--image-version",
        "220",
        "--api-signature",
        "263",
        "--media-referer",
        "https://ref.example.test/player",
        "--stb-lang",
        "en_US",
        "--timezone",
        "UTC",
        "--client-type",
        "STB",
        "--num-banks",
        "2",
        "--video-out",
        "hdmi",
        "--hd",
        "true",
        "--connections",
        "8",
        "--chunk-size-mb",
        "4",
        "--secrets-json-stdin",
    ]);
    assert!(parsed.is_ok(), "expected valid add command: {parsed:?}");

    let edit = Cli::try_parse_from([
        "fedelm",
        "providers",
        "edit",
        "Living Room",
        "--clear-secret",
        "signature",
        "--clear-secret",
        "device_id2",
    ]);
    assert!(edit.is_ok(), "expected valid edit command: {edit:?}");

    assert!(Cli::try_parse_from(["fedelm", "downloads", "list", "--json"]).is_ok());
    assert!(Cli::try_parse_from(["fedelm", "downloads", "resume", "--all"]).is_ok());
    assert!(Cli::try_parse_from([
        "fedelm",
        "downloads",
        "discard",
        "00000000-0000-0000-0000-000000000000",
        "--yes"
    ])
    .is_ok());
    assert!(Cli::try_parse_from(["fedelm", "download", "Show", "--all-seasons"]).is_ok());
    assert!(Cli::try_parse_from([
        "fedelm",
        "download",
        "Show",
        "--all-seasons",
        "--season",
        "1"
    ])
    .is_err());
}

#[test]
fn clap_rejects_secret_argv_flags_and_clearing_mac() {
    for forbidden in [
        vec![
            "fedelm",
            "providers",
            "add",
            "--name",
            "A",
            "--url",
            "https://p.test/server/load.php",
            "--mac",
            "00:1A:79:00:00:01",
        ],
        vec![
            "fedelm",
            "providers",
            "add",
            "--name",
            "A",
            "--url",
            "https://p.test/server/load.php",
            "--password",
            "secret",
        ],
        vec![
            "fedelm",
            "providers",
            "add",
            "--name",
            "A",
            "--url",
            "https://p.test/server/load.php",
            "--sn",
            "FAKE123456789",
        ],
        vec![
            "fedelm",
            "providers",
            "add",
            "--name",
            "A",
            "--url",
            "https://p.test/server/load.php",
            "--device-id",
            "abc",
        ],
        vec![
            "fedelm",
            "providers",
            "add",
            "--name",
            "A",
            "--url",
            "https://p.test/server/load.php",
            "--device-id2",
            "abc",
        ],
        vec![
            "fedelm",
            "providers",
            "add",
            "--name",
            "A",
            "--url",
            "https://p.test/server/load.php",
            "--signature",
            "abc",
        ],
        vec!["fedelm", "providers", "edit", "A", "--clear-secret", "mac"],
    ] {
        assert!(
            Cli::try_parse_from(forbidden.clone()).is_err(),
            "must reject forbidden argv: {forbidden:?}"
        );
    }
}

async fn run_cmd(
    args: &[&str],
    stdin_data: &str,
    store: &Arc<SqliteProviderStore>,
    secrets: &Arc<MemorySecretStore>,
) -> (i32, String) {
    let cli = Cli::try_parse_from(args).expect("valid cli args");
    let mut input = Cursor::new(stdin_data.as_bytes().to_vec());
    let mut output = Vec::new();
    let muxer = Arc::new(FfmpegMuxer::new(None, None));
    let store_port: Arc<dyn ProviderStorePort> = store.clone();
    let history_port: Arc<dyn DownloadHistoryStorePort> = store.clone();
    let secret_port: Arc<dyn SecretStorePort> = secrets.clone();
    let code = run_with_deps(
        cli,
        store_port,
        history_port,
        secret_port,
        muxer,
        &mut input,
        &mut output,
    )
    .await
    .expect("run_with_deps ok");
    (code, String::from_utf8(output).expect("utf8 stdout"))
}

async fn mount_stalker_mocks(server: &MockServer) {
    Mock::given(query_param("action", "get_genres"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "js": [{ "id": "*", "title": "All", "alias": "all", "censored": "0" }]
        })))
        .mount(server)
        .await;
    Mock::given(query_param("action", "handshake"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "js": { "token": "FAKE_TOKEN", "random": "FAKE_RAND" }
        })))
        .mount(server)
        .await;
    Mock::given(query_param("action", "get_profile"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "js": { "id": 1 } })))
        .mount(server)
        .await;
    Mock::given(query_param("action", "get_ordered_list"))
        .and(query_param("movie_id", "v1"))
        .and(query_param("season_id", "0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "js": {
                "total_items": 1,
                "max_page_items": 14,
                "data": [{
                    "id": "s1",
                    "video_id": "v1",
                    "name": "Season 1",
                    "is_season": "1",
                    "season_number": "1"
                }]
            }
        })))
        .mount(server)
        .await;
    Mock::given(query_param("action", "get_ordered_list"))
        .and(query_param("movie_id", "v1"))
        .and(query_param("season_id", "s1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "js": {
                "total_items": 1,
                "max_page_items": 14,
                "data": [{
                    "id": "e1",
                    "name": "Pilot",
                    "is_episode": "1",
                    "series_number": "1",
                    "cmd": "cmd_e1"
                }]
            }
        })))
        .mount(server)
        .await;
    Mock::given(query_param("action", "get_ordered_list"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "js": {
                "total_items": 1,
                "max_page_items": 14,
                "data": [{
                    "id": "v1",
                    "name": "Shaque",
                    "is_series": "1",
                    "year": "2024",
                    "rating_imdb": "8.4"
                }]
            }
        })))
        .mount(server)
        .await;
}

async fn assert_profile_headers_and_secrets(server: &MockServer) {
    let reqs = server.received_requests().await.expect("reqs");
    let prof_req = reqs
        .iter()
        .find(|r| r.url.query().unwrap_or("").contains("get_profile"))
        .expect("profile request");
    assert_eq!(
        prof_req
            .headers
            .get("user-agent")
            .and_then(|v| v.to_str().ok()),
        Some("FedelmTestUA/1.0")
    );
    let q = prof_req.url.query().unwrap_or("");
    assert!(q.contains("sn=FAKE123456789"), "missing sn in {q}");
    assert!(
        q.contains(&format!("device_id={}", "a".repeat(64))),
        "missing device_id in {q}"
    );
}

#[tokio::test]
async fn headless_end_to_end_add_edit_test_search_get_list_with_device_identity() {
    let server = MockServer::start().await;
    mount_stalker_mocks(&server).await;

    let tmp = TempDir::new().expect("temp dir");
    let db = tmp.path().join("cli_test.db");
    let store = Arc::new(SqliteProviderStore::open(&db).expect("open sqlite"));
    let secrets = Arc::new(MemorySecretStore::new());
    let portal_url = format!("{}/server/load.php", server.uri());

    let secrets_json = json!({
        "mac": "00:1A:79:00:00:01",
        "serial_number": "FAKE123456789",
        "device_id": "a".repeat(64),
        "signature": "c".repeat(64)
    })
    .to_string();

    let (code, _) = run_cmd(
        &[
            "fedelm",
            "providers",
            "add",
            "--name",
            "Lab Portal",
            "--url",
            &portal_url,
            "--allow-insecure-http",
            "--preset",
            "mag254",
            "--user-agent",
            "FedelmTestUA/1.0",
            "--secrets-json-stdin",
        ],
        &secrets_json,
        &store,
        &secrets,
    )
    .await;
    assert_eq!(code, 0);

    let (code, test_out) = run_cmd(
        &["fedelm", "providers", "test", "Lab Portal", "--json"],
        "",
        &store,
        &secrets,
    )
    .await;
    assert_eq!(code, 0, "test output: {test_out}");
    let report: Value = serde_json::from_str(&test_out).expect("json report");
    assert_eq!(report["overall_status"], "ok");

    assert_profile_headers_and_secrets(&server).await;

    let (code, _) = run_cmd(
        &[
            "fedelm",
            "providers",
            "edit",
            "Lab Portal",
            "--clear-secret",
            "signature",
        ],
        "",
        &store,
        &secrets,
    )
    .await;
    assert_eq!(code, 0);
    let saved = store.list_providers().await.expect("list");
    assert!(!saved[0].identity_summary.has_signature);
    assert!(saved[0].identity_summary.has_serial_number);

    let (code, search_out) = run_cmd(
        &["fedelm", "search", "Shaque", "--json"],
        "",
        &store,
        &secrets,
    )
    .await;
    assert_eq!(code, 0);
    let search_json: Value = serde_json::from_str(&search_out).expect("search json");
    assert_eq!(search_json["items"][0]["name"], "Shaque");

    let (code, get_out) =
        run_cmd(&["fedelm", "get", "Shaque", "--json"], "", &store, &secrets).await;
    assert_eq!(code, 0);
    let get_json: Value = serde_json::from_str(&get_out).expect("get json");
    assert_eq!(get_json["id"], "v1");

    let (code, dl_out) = run_cmd(
        &["fedelm", "downloads", "list", "--json"],
        "",
        &store,
        &secrets,
    )
    .await;
    assert_eq!(code, 0);
    assert_eq!(dl_out.trim(), "[]");

    let (code, list_out) = run_cmd(
        &["fedelm", "list", "Shaque", "--season", "1", "--json"],
        "",
        &store,
        &secrets,
    )
    .await;
    assert_eq!(code, 0);
    let list_json: Value = serde_json::from_str(&list_out).expect("list json");
    assert_eq!(list_json[0]["name"], "Pilot");
}

#[test]
fn binary_smoke_help_rejects_mac_and_lists_empty_db() {
    let bin = env!("CARGO_BIN_EXE_fedelm");

    let ver = Command::new(bin)
        .arg("--version")
        .output()
        .expect("run --version");
    assert!(ver.status.success(), "expected --version exit 0");
    assert_eq!(
        String::from_utf8(ver.stdout).expect("utf8 version").trim(),
        format!("fedelm {}", env!("CARGO_PKG_VERSION"))
    );

    let help = Command::new(bin)
        .arg("--help")
        .output()
        .expect("run --help");
    assert!(help.status.success());
    let help_text = String::from_utf8(help.stdout).expect("utf8 help");
    assert!(
        !help_text.contains('`'),
        "CLI --help must not contain literal markdown backticks: {help_text}"
    );

    let dl_help = Command::new(bin)
        .args(["download", "--help"])
        .output()
        .expect("run download --help");
    assert!(dl_help.status.success());
    let dl_help_text = String::from_utf8(dl_help.stdout).expect("utf8 download help");
    assert!(
        !dl_help_text.contains('`'),
        "download --help must not contain literal markdown backticks: {dl_help_text}"
    );

    let bad = Command::new(bin)
        .args([
            "providers",
            "add",
            "--name",
            "X",
            "--url",
            "https://portal.example.test/server/load.php",
            "--mac",
            "00:1A:79:00:00:01",
        ])
        .output()
        .expect("run rejected --mac");
    assert!(!bad.status.success());

    let tmp = TempDir::new().expect("temp dir");
    let db = tmp.path().join("smoke.db");
    let out = Command::new(bin)
        .args([
            "--memory-secrets",
            "--db-path",
            &db.to_string_lossy(),
            "providers",
            "list",
            "--json",
        ])
        .output()
        .expect("run providers list");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).expect("utf8");
    assert_eq!(stdout.trim(), "[]");
}

#[test]
fn clap_rejects_opensubtitles_secret_argv_flags() {
    for forbidden in [
        vec![
            "fedelm",
            "config",
            "opensubtitles",
            "--api-key",
            "test-api-key-placeholder",
        ],
        vec!["fedelm", "config", "opensubtitles", "--password", "secret"],
    ] {
        assert!(
            Cli::try_parse_from(forbidden.clone()).is_err(),
            "must reject forbidden OpenSubtitles argv: {forbidden:?}"
        );
    }
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn headless_opensubtitles_config_test_and_subtitles_attach_e2e() {
    use app_cli::headless::run_with_subtitles;
    use app_core::subtitle_service::SubtitleService;
    use app_domain::ports::{MuxerPort, SettingsStorePort};
    use app_domain::subtitle::OutputContainer;
    use app_infra::opensubtitles_http::{HttpSubtitleFetcher, OpenSubtitlesHttpAdapter};

    let os_api = MockServer::start().await;
    let cdn = MockServer::start().await;
    let srt = "1\n00:00:00,100 --> 00:00:00,900\nCLI attached subtitle\n";

    Mock::given(wiremock::matchers::path("/api/v1/infos/languages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": [] })))
        .mount(&os_api)
        .await;
    Mock::given(wiremock::matchers::path("/api/v1/subtitles"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{
                "attributes": {
                    "language": "en",
                    "release": "Demo.240p",
                    "moviehash_match": false,
                    "from_trusted": true,
                    "machine_translated": false,
                    "ai_translated": false,
                    "hearing_impaired": false,
                    "ratings": 9.0,
                    "download_count": 200,
                    "files": [{ "file_id": 701, "file_name": "demo.srt" }]
                }
            }]
        })))
        .mount(&os_api)
        .await;
    Mock::given(wiremock::matchers::path("/api/v1/download"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "link": format!("{}/demo.srt", cdn.uri()),
            "file_name": "demo.srt",
            "remaining": 16,
            "reset_time": "2026-12-30T00:00:00Z"
        })))
        .mount(&os_api)
        .await;
    Mock::given(wiremock::matchers::path("/demo.srt"))
        .respond_with(ResponseTemplate::new(200).set_body_string(srt))
        .mount(&cdn)
        .await;

    let tmp = TempDir::new().expect("temp dir");
    let store = Arc::new(SqliteProviderStore::open_in_memory().expect("sqlite"));
    let secrets = Arc::new(MemorySecretStore::new());
    let muxer = Arc::new(FfmpegMuxer::from_path());
    let os_adapter = Arc::new(
        OpenSubtitlesHttpAdapter::with_base_url_for_test(&format!("{}/api/v1", os_api.uri()))
            .expect("os adapter"),
    );
    let settings_port: Arc<dyn SettingsStorePort> = store.clone();
    let sub_svc = Arc::new(SubtitleService::new(
        os_adapter,
        settings_port,
        secrets.clone(),
        Arc::new(HttpSubtitleFetcher::new().expect("fetcher")),
    ));

    let run_sub = |args: &[&str], stdin_data: &str| {
        let store = store.clone();
        let secrets = secrets.clone();
        let muxer = muxer.clone();
        let sub_svc = sub_svc.clone();
        let owned_args: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
        let data = stdin_data.as_bytes().to_vec();
        async move {
            let cli = Cli::try_parse_from(owned_args).expect("parse cli");
            let mut input = Cursor::new(data);
            let mut output = Vec::new();
            let store_p: Arc<dyn ProviderStorePort> = store.clone();
            let hist_p: Arc<dyn DownloadHistoryStorePort> = store;
            let sec_p: Arc<dyn SecretStorePort> = secrets;
            let code = run_with_subtitles(
                cli,
                store_p,
                hist_p,
                sec_p,
                muxer,
                Some(sub_svc),
                &mut input,
                &mut output,
            )
            .await
            .expect("run ok");
            (code, String::from_utf8(output).expect("utf8"))
        }
    };

    let (code, cfg_out) = run_sub(
        &[
            "fedelm",
            "config",
            "opensubtitles",
            "--enabled",
            "true",
            "--api-key-stdin",
            "--languages",
            "eng,hin",
        ],
        "test-api-key-placeholder\n",
    )
    .await;
    assert_eq!(code, 0, "cfg out: {cfg_out}");
    assert!(cfg_out.contains("has_api_key=true"));

    let (code, test_out) =
        run_sub(&["fedelm", "config", "opensubtitles", "test", "--json"], "").await;
    assert_eq!(code, 0, "test out: {test_out}");
    let parsed: Value = serde_json::from_str(&test_out).expect("valid json");
    assert_eq!(parsed["ok"], true);

    // Create synthetic 1s MP4 via ffmpeg, then attach soft subtitle via CLI.
    let mp4_path = tmp.path().join("sample.mp4");
    let gen = Command::new("ffmpeg")
        .args([
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=320x240:rate=25:duration=1",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=1",
            "-c:v",
            "mpeg4",
            "-c:a",
            "aac",
        ])
        .arg(&mp4_path)
        .status()
        .expect("ffmpeg available");
    assert!(gen.success());

    let mp4_str = mp4_path.to_string_lossy().into_owned();
    let (code, attach_out) = run_sub(
        &[
            "fedelm",
            "subtitles",
            "attach",
            &mp4_str,
            "--title",
            "Sample Film",
            "--lang",
            "eng",
            "--container",
            "mp4",
        ],
        "",
    )
    .await;
    assert_eq!(code, 0, "attach out: {attach_out}");
    assert!(attach_out.contains("eng (mov_text)"));

    let verified = muxer
        .probe_video_info(&mp4_path, OutputContainer::Mp4)
        .await
        .expect("probe");
    assert_eq!(verified.subtitles.len(), 1);
    assert_eq!(verified.subtitles[0].codec_name, "mov_text");
}

#[test]
fn clap_accepts_prompt_flags_and_rejects_conflicting_opensubtitles_flags() {
    assert!(Cli::try_parse_from([
        "fedelm",
        "config",
        "opensubtitles",
        "--prompt-api-key",
        "--prompt-password",
    ])
    .is_ok());
    for bad in [
        vec![
            "fedelm",
            "config",
            "opensubtitles",
            "--prompt-api-key",
            "--api-key-stdin",
        ],
        vec![
            "fedelm",
            "config",
            "opensubtitles",
            "--prompt-api-key",
            "--clear-api-key",
        ],
        vec![
            "fedelm",
            "config",
            "opensubtitles",
            "--prompt-password",
            "--password-stdin",
        ],
        vec![
            "fedelm",
            "config",
            "opensubtitles",
            "--prompt-password",
            "--clear-password",
        ],
    ] {
        assert!(
            Cli::try_parse_from(bad.clone()).is_err(),
            "must reject conflicting flags: {bad:?}"
        );
    }

    let bin = env!("CARGO_BIN_EXE_fedelm");
    let tmp = TempDir::new().expect("temp dir");
    let db = tmp.path().join("nontty.db");
    let out = Command::new(bin)
        .args([
            "--memory-secrets",
            "--db-path",
            &db.to_string_lossy(),
            "config",
            "opensubtitles",
            "--prompt-api-key",
        ])
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run non-tty prompt");
    assert!(
        !out.status.success(),
        "non-TTY --prompt-api-key must fail cleanly"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("interactive terminal"),
        "expected TTY guidance in stderr, got: {stderr}"
    );
}

#[test]
fn clap_accepts_update_and_no_update_check_flags() {
    let chk = Cli::try_parse_from([
        "fedelm",
        "update",
        "--check",
        "--json",
        "--version",
        "v0.3.0",
    ])
    .expect("parse update");
    assert!(chk.command.is_some());

    let no_upd = Cli::try_parse_from(["fedelm", "--no-update-check"]).expect("parse flag");
    assert!(no_upd.no_update_check);

    let bin = env!("CARGO_BIN_EXE_fedelm");
    let help = Command::new(bin)
        .args(["update", "--help"])
        .output()
        .expect("run update --help");
    assert!(help.status.success());
    let text = String::from_utf8(help.stdout).expect("utf8");
    assert!(!text.contains('`'), "no backticks in update --help");
    for forbidden in ["IDM", "Apple-native", "macOS-style", "Finder-style"] {
        assert!(
            !text.contains(forbidden),
            "forbidden brand string '{forbidden}' in update --help"
        );
    }
}

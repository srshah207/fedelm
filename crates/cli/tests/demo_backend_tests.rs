//! WHAT: Unit tests for `DemoBackend` and `fedelm --demo` CLI argument validation.
//! WHY:  Guarantees demo mode runs offline without touching DB/keyring and rejects subcommands.
//! FLOW: `DemoBackend` / `Cli::try_parse_from` -> State & diagnostic assertions.

use app_cli::demo_backend::DemoBackend;
use app_cli::headless_args::{validate_demo_args, Cli};
use app_domain::download::DownloadStatus;
use app_domain::provider::TestStatus;
use app_domain::vod::CatalogQuery;
use app_tui::backend::AppBackend;
use clap::Parser;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[test]
fn clap_accepts_demo_flag_and_rejects_with_subcommand() {
    let ok_cli = Cli::try_parse_from(["fedelm", "--demo"]).expect("parse --demo");
    assert!(ok_cli.demo);
    assert!(validate_demo_args(&ok_cli).is_ok());

    let bad_cli =
        Cli::try_parse_from(["fedelm", "--demo", "providers", "list"]).expect("clap parses");
    assert!(validate_demo_args(&bad_cli).is_err());
}

#[tokio::test]
async fn demo_backend_exposes_providers_catalog_5stage_test_and_pause_resume() {
    let backend = DemoBackend::new();

    let providers = backend.load_providers().await.expect("providers");
    assert_eq!(providers.len(), 2);
    assert!(providers[0].is_active);

    let page = backend
        .load_catalog_page(CatalogQuery::default())
        .await
        .expect("catalog");
    assert_eq!(page.items.len(), 12);

    let (tx, mut rx) = mpsc::channel(32);
    let report = backend
        .test_saved_provider(providers[0].id, None, tx, CancellationToken::new())
        .await
        .expect("5-stage test");
    assert_eq!(report.overall_status, TestStatus::Ok);
    assert_eq!(report.steps.len(), 5);
    assert!(rx.recv().await.is_some());

    let jobs = backend.list_downloads().await.expect("jobs");
    let active = jobs
        .iter()
        .find(|j| j.status == DownloadStatus::Downloading)
        .expect("active demo job");
    backend.pause_download(active.id).await.expect("pause");
    let after_pause = backend.list_downloads().await.expect("after pause");
    assert_eq!(
        after_pause
            .iter()
            .find(|j| j.id == active.id)
            .map(|j| j.status),
        Some(DownloadStatus::Paused)
    );
    let resumed = backend.resume_download(active.id).await.expect("resume");
    assert_eq!(resumed.status, DownloadStatus::Downloading);
}

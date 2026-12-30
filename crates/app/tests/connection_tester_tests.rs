//! WHAT: End-to-end `wiremock` tests for the streaming 5-stage `ConnectionTester`.
//! WHY:  Verifies stage ordering, failure attribution, secret safety, persistence, and cancel.
//! FLOW: `wiremock` portal + `ConnectionTester` -> `mpsc` step events + `ConnectionReport`.

use std::sync::Arc;
use std::time::Duration;

use app_core::connection_tester::{ConnectionTester, ConnectionTesterConfig, TestTarget};
use app_domain::device_profile::{DeviceIdentitySummary, DeviceProfile, DeviceSecrets};
use app_domain::ports::ProviderStorePort;
use app_domain::provider::{
    DiagnosticStage, DiagnosticStatus, DiagnosticStepUpdate, ProviderDraft, ProviderProfile,
    SecretBackend, TestStatus,
};
use app_domain::value_objects::{MacAddress, PortalUrl, QualityHeight};
use app_infra::sqlite_store::SqliteProviderStore;
use app_infra::stalker_http::StalkerHttpAdapter;
use jiff::Timestamp;
use serde_json::json;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use wiremock::matchers::{path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn draft_for(uri: &str, allow_http: bool) -> ProviderDraft {
    let url =
        PortalUrl::parse(&format!("{uri}/server/load.php"), true).expect("valid mock portal URL");
    ProviderDraft {
        name: "Test Portal".to_owned(),
        portal_url: url,
        allow_insecure_http: allow_http,
        secret_backend: SecretBackend::Memory,
        mac: MacAddress::parse("00:1A:79:00:00:01").expect("valid dummy MAC"),
        portal_username: None,
        portal_password: None,
        default_language: None,
        default_quality: QualityHeight::new(1080).expect("valid quality"),
        default_output_dir: None,
        max_connections: 8,
        max_concurrent_jobs: 2,
        chunk_size_mb: 4,
        device_profile: DeviceProfile::default(),
        device_secrets: DeviceSecrets::default(),
    }
}

fn tester_with_store(store: Option<Arc<dyn ProviderStorePort>>) -> ConnectionTester {
    ConnectionTester::new(
        Arc::new(|draft: &ProviderDraft| {
            let adapter = StalkerHttpAdapter::new(draft.portal_url.clone(), draft.mac.clone())?;
            Ok(Arc::new(adapter))
        }),
        store,
        ConnectionTesterConfig {
            stage_timeout: Duration::from_secs(5),
        },
    )
}

async fn collect_updates(
    mut rx: mpsc::Receiver<DiagnosticStepUpdate>,
) -> Vec<DiagnosticStepUpdate> {
    let mut updates = Vec::new();
    while let Some(u) = rx.recv().await {
        updates.push(u);
    }
    updates
}

#[tokio::test]
async fn happy_path_emits_all_five_stages_and_persists_result() {
    let server = MockServer::start().await;
    Mock::given(query_param("action", "get_genres"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"js": [{"id": "1", "title": "All"}]})),
        )
        .mount(&server)
        .await;
    Mock::given(query_param("action", "get_profile"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"js": {"status": "0"}})))
        .mount(&server)
        .await;
    Mock::given(query_param("action", "get_ordered_list"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"js": {"total_items": 25, "data": []}})),
        )
        .mount(&server)
        .await;

    let store = Arc::new(SqliteProviderStore::open_in_memory().unwrap());
    let now = Timestamp::now();
    let provider_id = Uuid::new_v4();
    let draft = draft_for(&server.uri(), true);
    store
        .create_provider(&ProviderProfile {
            id: provider_id,
            name: draft.name.clone(),
            portal_url: draft.portal_url.clone(),
            allow_insecure_http: true,
            secret_backend: SecretBackend::Memory,
            has_portal_auth: false,
            portal_username: None,
            default_language: None,
            default_quality: QualityHeight::new(1080).unwrap(),
            default_output_dir: None,
            max_connections: 8,
            max_concurrent_jobs: 2,
            chunk_size_mb: 4,
            device_profile: DeviceProfile::default(),
            identity_summary: DeviceIdentitySummary::default(),
            is_active: true,
            last_test_status: None,
            last_test_latency_ms: None,
            last_test_message: None,
            last_tested_at: None,
            created_at: now,
            updated_at: now,
        })
        .await
        .unwrap();

    let (tx, rx) = mpsc::channel(32);
    let collector = tokio::spawn(collect_updates(rx));
    let tester = tester_with_store(Some(store.clone()));

    let report = tester
        .run(
            TestTarget {
                provider_id: Some(provider_id),
                draft,
            },
            tx,
            CancellationToken::new(),
        )
        .await
        .unwrap();

    let updates = collector.await.unwrap();
    assert_eq!(report.overall_status, TestStatus::Ok);
    assert_eq!(report.steps.len(), 5);
    assert!(report
        .steps
        .iter()
        .all(|s| s.status == DiagnosticStatus::Passed));
    for stage in DiagnosticStage::ALL {
        assert!(updates
            .iter()
            .any(|u| u.stage == stage && u.status == DiagnosticStatus::Running));
        assert!(updates
            .iter()
            .any(|u| u.stage == stage && u.status == DiagnosticStatus::Passed));
    }

    let persisted = store.get_provider(provider_id).await.unwrap();
    assert_eq!(persisted.last_test_status, Some(TestStatus::Ok));
    assert!(persisted.last_test_latency_ms.is_some());
}

#[tokio::test]
async fn fails_at_endpoint_validation_when_http_disallowed() {
    let server = MockServer::start().await;
    let draft = draft_for(&server.uri(), false);
    let (tx, rx) = mpsc::channel(32);
    let tester = tester_with_store(None);

    let report = tester
        .run(
            TestTarget {
                provider_id: None,
                draft,
            },
            tx,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    drop(rx);

    assert_eq!(report.overall_status, TestStatus::Failed);
    assert_eq!(report.steps[0].stage, DiagnosticStage::EndpointValidation);
    assert_eq!(report.steps[0].status, DiagnosticStatus::Failed);
    assert!(report.steps[1..]
        .iter()
        .all(|s| s.status == DiagnosticStatus::Skipped));
}

#[tokio::test]
async fn fails_at_reachability_on_redirect_with_hint() {
    let server = MockServer::start().await;
    Mock::given(path("/server/load.php"))
        .respond_with(
            ResponseTemplate::new(302).insert_header("Location", "https://portal.example.test/c/"),
        )
        .mount(&server)
        .await;

    let draft = draft_for(&server.uri(), true);
    let (tx, _rx) = mpsc::channel(32);
    let tester = tester_with_store(None);
    let report = tester
        .run(
            TestTarget {
                provider_id: None,
                draft,
            },
            tx,
            CancellationToken::new(),
        )
        .await
        .unwrap();

    assert_eq!(report.overall_status, TestStatus::Failed);
    assert_eq!(report.steps[1].stage, DiagnosticStage::NetworkReachability);
    assert_eq!(report.steps[1].status, DiagnosticStatus::Failed);
    assert!(report.steps[1]
        .detail
        .as_deref()
        .unwrap()
        .contains("/server/load.php"));
}

#[tokio::test]
async fn fails_at_handshake_profile_and_catalog_stages() {
    // Stage 3: Handshake unauthorized
    let s3 = MockServer::start().await;
    Mock::given(query_param("action", "get_genres"))
        .respond_with(ResponseTemplate::new(200).set_body_string("Authorization failed"))
        .mount(&s3)
        .await;
    Mock::given(query_param("action", "handshake"))
        .respond_with(ResponseTemplate::new(200).set_body_string("Authorization failed"))
        .mount(&s3)
        .await;

    let (tx, _rx) = mpsc::channel(32);
    let r3 = tester_with_store(None)
        .run(
            TestTarget {
                provider_id: None,
                draft: draft_for(&s3.uri(), true),
            },
            tx,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(r3.steps[2].status, DiagnosticStatus::Failed);
    assert!(!r3.summary.contains("1A:79"));

    // Stage 4: Profile requires 2-step auth
    let s4 = MockServer::start().await;
    Mock::given(query_param("action", "get_genres"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"js": []})))
        .mount(&s4)
        .await;
    Mock::given(query_param("action", "get_profile"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"js": {"status": "2"}})))
        .mount(&s4)
        .await;

    let (tx, _rx) = mpsc::channel(32);
    let r4 = tester_with_store(None)
        .run(
            TestTarget {
                provider_id: None,
                draft: draft_for(&s4.uri(), true),
            },
            tx,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(r4.steps[3].status, DiagnosticStatus::Failed);

    // Stage 5: Catalog probe HTTP 500
    let s5 = MockServer::start().await;
    Mock::given(query_param("action", "get_genres"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"js": []})))
        .mount(&s5)
        .await;
    Mock::given(query_param("action", "get_profile"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"js": {"status": "0"}})))
        .mount(&s5)
        .await;
    Mock::given(query_param("action", "get_ordered_list"))
        .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
        .mount(&s5)
        .await;

    let (tx, _rx) = mpsc::channel(32);
    let r5 = tester_with_store(None)
        .run(
            TestTarget {
                provider_id: None,
                draft: draft_for(&s5.uri(), true),
            },
            tx,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(r5.steps[4].status, DiagnosticStatus::Failed);
}

#[tokio::test]
async fn cancellation_stops_pipeline_cleanly() {
    let server = MockServer::start().await;
    let cancel = CancellationToken::new();
    cancel.cancel();

    let (tx, _rx) = mpsc::channel(32);
    let err = tester_with_store(None)
        .run(
            TestTarget {
                provider_id: None,
                draft: draft_for(&server.uri(), true),
            },
            tx,
            cancel,
        )
        .await
        .unwrap_err();
    assert_eq!(err, app_domain::error::DomainError::Cancelled);
}

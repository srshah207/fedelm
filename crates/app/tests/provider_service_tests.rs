//! WHAT: Unit tests for `ProviderService` coordinating store and secret vault ports.
//! WHY:  Guarantees secret rollback on DB errors, first-active semantics, and cleanup on delete.
//! FLOW: Mock ports -> `ProviderService` calls -> Interaction & result assertions.

use std::sync::Arc;

use app_core::provider_service::ProviderService;
use app_domain::device_profile::{
    DeviceIdentitySummary, DeviceProfile, DeviceSecrets, ProviderSecretKind, SecretPatch,
};
use app_domain::error::DomainError;
use app_domain::ports::{
    MockProviderStorePort, MockSecretStorePort, ProviderPatch, SecretStorePort,
};
use app_domain::provider::{ProviderDraft, ProviderProfile, SecretBackend};
use app_domain::value_objects::{MacAddress, PortalUrl, QualityHeight};
use jiff::Timestamp;
use mockall::predicate::eq;
use secrecy::SecretString;
use uuid::Uuid;

fn draft(name: &str) -> ProviderDraft {
    ProviderDraft {
        name: name.to_owned(),
        portal_url: PortalUrl::parse("https://portal.example.test/server/load.php", false)
            .expect("valid test portal URL"),
        allow_insecure_http: false,
        secret_backend: SecretBackend::Keyring,
        mac: MacAddress::parse("00:1A:79:00:00:01").expect("valid dummy MAC"),
        portal_username: Some("demo".to_owned()),
        portal_password: Some(SecretString::from("demo-pass".to_owned())),
        default_language: Some("English".to_owned()),
        default_quality: QualityHeight::new(1080).expect("valid quality"),
        default_output_dir: None,
        max_connections: 8,
        max_concurrent_jobs: 2,
        chunk_size_mb: 4,
        device_profile: DeviceProfile::default(),
        device_secrets: DeviceSecrets::default(),
    }
}

fn existing_profile(id: Uuid, name: &str) -> ProviderProfile {
    let now = Timestamp::now();
    ProviderProfile {
        id,
        name: name.to_owned(),
        portal_url: PortalUrl::parse("https://portal.example.test/server/load.php", false)
            .expect("valid test portal URL"),
        allow_insecure_http: false,
        secret_backend: SecretBackend::Keyring,
        has_portal_auth: true,
        portal_username: Some("demo".to_owned()),
        default_language: Some("English".to_owned()),
        default_quality: QualityHeight::new(1080).expect("valid quality"),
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
    }
}

#[tokio::test]
async fn create_provider_marks_first_active_and_stores_secrets_first() {
    let mut store = MockProviderStorePort::new();
    let mut secrets = MockSecretStorePort::new();

    store
        .expect_list_providers()
        .times(1)
        .returning(|| Ok(vec![]));
    secrets.expect_set_mac().times(1).returning(|_, _| Ok(()));
    secrets
        .expect_set_password()
        .times(1)
        .returning(|_, _| Ok(()));
    store
        .expect_create_provider()
        .times(1)
        .withf(|p| p.is_active && p.has_portal_auth)
        .returning(|_| Ok(()));

    let svc = ProviderService::new(Arc::new(store), Arc::new(secrets));
    let created = svc.add_provider(draft("Primary")).await.unwrap();
    assert!(created.is_active);
    assert!(created.has_portal_auth);
}

#[tokio::test]
async fn create_provider_rolls_back_secrets_when_db_insert_fails() {
    let mut store = MockProviderStorePort::new();
    let mut secrets = MockSecretStorePort::new();

    store
        .expect_list_providers()
        .times(1)
        .returning(|| Ok(vec![]));
    secrets.expect_set_mac().times(1).returning(|_, _| Ok(()));
    secrets
        .expect_set_password()
        .times(1)
        .returning(|_, _| Ok(()));
    store
        .expect_create_provider()
        .times(1)
        .returning(|p| Err(DomainError::DuplicateProviderName(p.name.clone())));
    secrets
        .expect_delete_all_for_provider()
        .times(1)
        .returning(|_| Ok(()));

    let svc = ProviderService::new(Arc::new(store), Arc::new(secrets));
    assert!(matches!(
        svc.add_provider(draft("Dup")).await,
        Err(DomainError::DuplicateProviderName(_))
    ));
}

#[tokio::test]
async fn delete_provider_removes_row_and_cleans_secrets() {
    let id = Uuid::new_v4();
    let mut store = MockProviderStorePort::new();
    let mut secrets = MockSecretStorePort::new();

    store
        .expect_delete_provider()
        .with(eq(id))
        .times(1)
        .returning(|_| Ok(()));
    secrets
        .expect_delete_all_for_provider()
        .with(eq(id))
        .times(1)
        .returning(|_| Ok(()));

    let svc = ProviderService::new(Arc::new(store), Arc::new(secrets));
    svc.delete_provider(id).await.unwrap();
}

#[tokio::test]
async fn update_provider_metadata_does_not_touch_secrets() {
    let id = Uuid::new_v4();
    let mut store = MockProviderStorePort::new();
    let secrets = MockSecretStorePort::new();

    let expected = existing_profile(id, "Renamed");
    store
        .expect_update_provider()
        .with(
            eq(id),
            eq(ProviderPatch {
                name: Some("Renamed".to_owned()),
                ..ProviderPatch::default()
            }),
        )
        .times(1)
        .returning(move |_, _| Ok(expected.clone()));

    let svc = ProviderService::new(Arc::new(store), Arc::new(secrets));
    let updated = svc
        .update_metadata(
            id,
            ProviderPatch {
                name: Some("Renamed".to_owned()),
                ..ProviderPatch::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.name, "Renamed");
}

#[tokio::test]
async fn update_provider_applies_secret_patch_keep_replace_and_clear() {
    use app_infra::secret_store::MemorySecretStore;
    use app_infra::sqlite_store::SqliteProviderStore;
    use secrecy::ExposeSecret;

    let store = Arc::new(SqliteProviderStore::open_in_memory().unwrap());
    let secrets = Arc::new(MemorySecretStore::new());
    let svc = ProviderService::new(store.clone(), secrets.clone());

    let mut d = draft("Vault Test");
    d.device_secrets.serial_number = Some(SecretString::from("SNORIG1234567".to_owned()));
    d.device_secrets.signature = Some(SecretString::from("a".repeat(64)));
    let created = svc.add_provider(d).await.unwrap();
    assert!(created.identity_summary.has_serial_number);
    assert!(created.identity_summary.has_signature);

    // Keep SN, replace device_id, clear signature.
    let updated = svc
        .update_provider(
            created.id,
            ProviderPatch {
                device_id: SecretPatch::Replace(SecretString::from("b".repeat(64))),
                signature: SecretPatch::Clear,
                ..ProviderPatch::default()
            },
        )
        .await
        .unwrap();
    assert!(updated.identity_summary.has_serial_number);
    assert!(updated.identity_summary.has_device_id);
    assert!(!updated.identity_summary.has_signature);
    assert_eq!(
        secrets
            .get_secret(created.id, ProviderSecretKind::SerialNumber)
            .await
            .unwrap()
            .unwrap()
            .expose_secret(),
        "SNORIG1234567"
    );
    assert!(secrets
        .get_secret(created.id, ProviderSecretKind::Signature)
        .await
        .unwrap()
        .is_none());

    // Clearing MAC must fail.
    assert!(svc
        .update_provider(
            created.id,
            ProviderPatch {
                mac: SecretPatch::Clear,
                ..ProviderPatch::default()
            },
        )
        .await
        .is_err());

    // build_test_draft merges overrides strictly in RAM without persisting.
    let merged = svc
        .build_test_draft(
            created.id,
            Some(ProviderPatch {
                serial_number: SecretPatch::Replace(SecretString::from("TEMPOVERRIDE1".to_owned())),
                ..ProviderPatch::default()
            }),
        )
        .await
        .unwrap();
    assert_eq!(
        merged
            .device_secrets
            .serial_number
            .as_ref()
            .unwrap()
            .expose_secret(),
        "TEMPOVERRIDE1"
    );
    assert_eq!(
        secrets
            .get_secret(created.id, ProviderSecretKind::SerialNumber)
            .await
            .unwrap()
            .unwrap()
            .expose_secret(),
        "SNORIG1234567"
    );
}

#[tokio::test]
async fn update_provider_rolls_back_vault_secrets_on_store_failure() {
    use secrecy::ExposeSecret;

    let id = Uuid::new_v4();
    let mut store = MockProviderStorePort::new();
    let mut secrets = MockSecretStorePort::new();

    store
        .expect_get_provider()
        .with(eq(id))
        .times(1)
        .returning(move |_| Ok(existing_profile(id, "Primary")));
    secrets
        .expect_get_mac()
        .with(eq(id))
        .times(1)
        .returning(|_| Ok(Some(MacAddress::parse("00:1A:79:00:00:01").unwrap())));
    secrets
        .expect_get_secret()
        .with(eq(id), eq(ProviderSecretKind::Signature))
        .times(1)
        .returning(|_, _| Ok(Some(SecretString::from("old-sig-value".to_owned()))));
    secrets
        .expect_set_mac()
        .withf(|_, m| m.expose() == "00:1A:79:00:00:02")
        .times(1)
        .returning(|_, _| Ok(()));
    secrets
        .expect_delete_secret()
        .with(eq(id), eq(ProviderSecretKind::Signature))
        .times(1)
        .returning(|_, _| Ok(()));
    store
        .expect_update_provider()
        .with(eq(id), mockall::predicate::always())
        .times(1)
        .returning(|_, _| Err(DomainError::DuplicateProviderName("Taken".to_owned())));
    // Rollback must restore original MAC and original signature.
    secrets
        .expect_set_mac()
        .withf(|_, m| m.expose() == "00:1A:79:00:00:01")
        .times(1)
        .returning(|_, _| Ok(()));
    secrets
        .expect_set_secret()
        .withf(|_, kind, val| {
            *kind == ProviderSecretKind::Signature && val.expose_secret() == "old-sig-value"
        })
        .times(1)
        .returning(|_, _, _| Ok(()));

    let svc = ProviderService::new(Arc::new(store), Arc::new(secrets));
    let err = svc
        .update_provider(
            id,
            ProviderPatch {
                name: Some("Taken".to_owned()),
                mac: SecretPatch::Replace(SecretString::from("00:1A:79:00:00:02".to_owned())),
                signature: SecretPatch::Clear,
                ..ProviderPatch::default()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, DomainError::DuplicateProviderName(_)));
}

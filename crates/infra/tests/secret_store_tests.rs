//! WHAT: Tests for RAM and OS keyring secret store adapters.
//! WHY:  Confirms roundtrip storage, deletion cleanup, brand service ID, and Debug redaction.
//! FLOW: `SecretStorePort` calls -> `MemorySecretStore` / `OsKeyringSecretStore` -> Redaction checks.

use app_domain::brand::KEYRING_SERVICE;
use app_domain::device_profile::ProviderSecretKind;
use app_domain::ports::SecretStorePort;
use app_domain::value_objects::MacAddress;
use app_infra::secret_store::{
    mac_entry_key, password_entry_key, secret_entry_key, MemorySecretStore, OsKeyringSecretStore,
};
use secrecy::{ExposeSecret, SecretString};
use uuid::Uuid;

#[tokio::test]
async fn memory_secret_store_roundtrips_deletes_and_redacts_debug() {
    let store = MemorySecretStore::new();
    let id = Uuid::new_v4();
    let mac = MacAddress::parse("00:1A:79:00:00:01").unwrap();
    let password = SecretString::from("dummy-pass-123".to_owned());

    assert_eq!(store.get_mac(id).await.unwrap(), None);
    assert!(store.get_password(id).await.unwrap().is_none());

    store.set_mac(id, &mac).await.unwrap();
    store.set_password(id, &password).await.unwrap();

    assert_eq!(store.get_mac(id).await.unwrap(), Some(mac));
    assert_eq!(
        store
            .get_password(id)
            .await
            .unwrap()
            .map(|s| s.expose_secret().to_owned()),
        Some("dummy-pass-123".to_owned())
    );

    let debug = format!("{store:?}");
    assert!(!debug.contains("1A:79"));
    assert!(!debug.contains("dummy-pass-123"));

    store.delete_all_for_provider(id).await.unwrap();
    assert_eq!(store.get_mac(id).await.unwrap(), None);
    assert!(store.get_password(id).await.unwrap().is_none());
}

#[tokio::test]
async fn memory_secret_store_roundtrips_and_deletes_all_six_keys() {
    let store = MemorySecretStore::new();
    let id = Uuid::new_v4();
    let dummy = SecretString::from("fake-secret-value".to_owned());

    for kind in ProviderSecretKind::ALL {
        store.set_secret(id, kind, &dummy).await.unwrap();
        let got = store.get_secret(id, kind).await.unwrap().unwrap();
        assert_eq!(got.expose_secret(), "fake-secret-value");
        assert!(secret_entry_key(id, kind).starts_with(&format!("provider:{id}:")));
    }

    store
        .delete_secret(id, ProviderSecretKind::Signature)
        .await
        .unwrap();
    assert!(store
        .get_secret(id, ProviderSecretKind::Signature)
        .await
        .unwrap()
        .is_none());

    store.delete_all_for_provider(id).await.unwrap();
    for kind in ProviderSecretKind::ALL {
        assert!(store.get_secret(id, kind).await.unwrap().is_none());
    }
}

#[test]
fn os_keyring_store_uses_brand_service_key_format_and_redacts_debug() {
    let store = OsKeyringSecretStore::default();
    let id = Uuid::new_v4();

    assert_eq!(store.service(), KEYRING_SERVICE);
    assert_eq!(mac_entry_key(id), format!("provider:{id}:mac"));
    assert_eq!(password_entry_key(id), format!("provider:{id}:password"));
    assert!(!format!("{store:?}").contains("00:1A:79"));
}

#[tokio::test]
#[ignore = "mutates live OS vault; run manually pre-release"]
async fn os_keyring_live_roundtrip_smoke() {
    let store = OsKeyringSecretStore::default();
    let id = Uuid::new_v4();
    let mac = MacAddress::parse("00:1A:79:00:00:FF").unwrap();
    let dummy = SecretString::from("fake-smoke-secret-value".to_owned());

    // All 6 provider keys.
    store.set_mac(id, &mac).await.unwrap();
    assert_eq!(store.get_mac(id).await.unwrap(), Some(mac));
    for kind in ProviderSecretKind::ALL {
        if kind == ProviderSecretKind::Mac {
            continue;
        }
        store.set_secret(id, kind, &dummy).await.unwrap();
        assert_eq!(
            store
                .get_secret(id, kind)
                .await
                .unwrap()
                .map(|s| s.expose_secret().to_owned()),
            Some("fake-smoke-secret-value".to_owned())
        );
    }
    store.delete_all_for_provider(id).await.unwrap();
    for kind in ProviderSecretKind::ALL {
        assert!(store.get_secret(id, kind).await.unwrap().is_none());
    }

    // Both OpenSubtitles integration keys.
    for field in ["api_key", "password"] {
        store
            .set_integration_secret("opensubtitles", field, &dummy)
            .await
            .unwrap();
        assert_eq!(
            store
                .get_integration_secret("opensubtitles", field)
                .await
                .unwrap()
                .map(|s| s.expose_secret().to_owned()),
            Some("fake-smoke-secret-value".to_owned())
        );
        store
            .delete_integration_secret("opensubtitles", field)
            .await
            .unwrap();
        assert!(store
            .get_integration_secret("opensubtitles", field)
            .await
            .unwrap()
            .is_none());
    }
}

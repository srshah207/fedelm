//! WHAT: Secret storage adapters (thread-safe RAM vault + native OS keyring).
//! WHY:  Keeps MAC addresses and portal passwords out of plaintext SQLite and logs.
//! FLOW: `SecretStorePort` -> `MemorySecretStore` or `keyring::Entry` -> Redacted values.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, RwLock};

use app_domain::brand;
use app_domain::device_profile::ProviderSecretKind;
use app_domain::error::DomainError;
use app_domain::ports::SecretStorePort;
use app_domain::value_objects::MacAddress;
use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};
use uuid::Uuid;

#[must_use]
pub fn secret_entry_key(provider_id: Uuid, kind: ProviderSecretKind) -> String {
    format!("provider:{provider_id}:{}", kind.key_suffix())
}

#[must_use]
pub fn mac_entry_key(provider_id: Uuid) -> String {
    secret_entry_key(provider_id, ProviderSecretKind::Mac)
}

#[must_use]
pub fn password_entry_key(provider_id: Uuid) -> String {
    secret_entry_key(provider_id, ProviderSecretKind::Password)
}

#[must_use]
pub fn integration_secret_key(integration: &str, field: &str) -> String {
    format!("integration:{integration}:{field}")
}

/// Ephemeral RAM-only secret store for tests and headless/SSH sessions without a keyring.
#[derive(Clone, Default)]
pub struct MemorySecretStore {
    entries: Arc<RwLock<HashMap<String, SecretString>>>,
}

impl MemorySecretStore {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn write_entry(&self, key: String, value: SecretString) -> Result<(), DomainError> {
        let mut guard = self
            .entries
            .write()
            .map_err(|_| DomainError::SecretStore("memory vault lock poisoned".to_owned()))?;
        guard.insert(key, value);
        Ok(())
    }

    fn read_entry(&self, key: &str) -> Result<Option<SecretString>, DomainError> {
        let guard = self
            .entries
            .read()
            .map_err(|_| DomainError::SecretStore("memory vault lock poisoned".to_owned()))?;
        Ok(guard.get(key).cloned())
    }
}

impl fmt::Debug for MemorySecretStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.entries.read().map_or(0, |g| g.len());
        f.debug_struct("MemorySecretStore")
            .field("entry_count", &count)
            .finish()
    }
}

#[async_trait]
impl SecretStorePort for MemorySecretStore {
    async fn set_mac(&self, provider_id: Uuid, mac: &MacAddress) -> Result<(), DomainError> {
        self.write_entry(
            mac_entry_key(provider_id),
            SecretString::from(mac.expose().to_owned()),
        )
    }

    async fn get_mac(&self, provider_id: Uuid) -> Result<Option<MacAddress>, DomainError> {
        match self.read_entry(&mac_entry_key(provider_id))? {
            Some(secret) => MacAddress::parse(secret.expose_secret()).map(Some),
            None => Ok(None),
        }
    }

    async fn set_password(
        &self,
        provider_id: Uuid,
        password: &SecretString,
    ) -> Result<(), DomainError> {
        self.write_entry(password_entry_key(provider_id), password.clone())
    }

    async fn get_password(&self, provider_id: Uuid) -> Result<Option<SecretString>, DomainError> {
        self.read_entry(&password_entry_key(provider_id))
    }

    async fn set_secret(
        &self,
        provider_id: Uuid,
        kind: ProviderSecretKind,
        value: &SecretString,
    ) -> Result<(), DomainError> {
        self.write_entry(secret_entry_key(provider_id, kind), value.clone())
    }

    async fn get_secret(
        &self,
        provider_id: Uuid,
        kind: ProviderSecretKind,
    ) -> Result<Option<SecretString>, DomainError> {
        self.read_entry(&secret_entry_key(provider_id, kind))
    }

    async fn delete_secret(
        &self,
        provider_id: Uuid,
        kind: ProviderSecretKind,
    ) -> Result<(), DomainError> {
        let mut guard = self
            .entries
            .write()
            .map_err(|_| DomainError::SecretStore("memory vault lock poisoned".to_owned()))?;
        guard.remove(&secret_entry_key(provider_id, kind));
        Ok(())
    }

    async fn delete_all_for_provider(&self, provider_id: Uuid) -> Result<(), DomainError> {
        let mut guard = self
            .entries
            .write()
            .map_err(|_| DomainError::SecretStore("memory vault lock poisoned".to_owned()))?;
        for kind in ProviderSecretKind::ALL {
            guard.remove(&secret_entry_key(provider_id, kind));
        }
        Ok(())
    }

    async fn set_integration_secret(
        &self,
        integration: &str,
        field: &str,
        secret: &SecretString,
    ) -> Result<(), DomainError> {
        self.write_entry(integration_secret_key(integration, field), secret.clone())
    }

    async fn get_integration_secret(
        &self,
        integration: &str,
        field: &str,
    ) -> Result<Option<SecretString>, DomainError> {
        self.read_entry(&integration_secret_key(integration, field))
    }

    async fn delete_integration_secret(
        &self,
        integration: &str,
        field: &str,
    ) -> Result<(), DomainError> {
        let mut guard = self
            .entries
            .write()
            .map_err(|_| DomainError::SecretStore("memory vault lock poisoned".to_owned()))?;
        guard.remove(&integration_secret_key(integration, field));
        Ok(())
    }
}

/// Native OS credential vault adapter (Keychain / Credential Manager / Secret Service).
#[derive(Clone)]
pub struct OsKeyringSecretStore {
    service: String,
}

impl OsKeyringSecretStore {
    #[must_use]
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    #[must_use]
    pub fn service(&self) -> &str {
        &self.service
    }

    fn entry(&self, key: &str) -> Result<keyring::Entry, DomainError> {
        keyring::Entry::new(&self.service, key)
            .map_err(|e| DomainError::SecretStore(format!("keyring init failed: {e}")))
    }

    async fn set_raw(&self, key: String, value: SecretString) -> Result<(), DomainError> {
        let service = self.service.clone();
        tokio::task::spawn_blocking(move || {
            let entry = keyring::Entry::new(&service, &key)
                .map_err(|e| DomainError::SecretStore(format!("keyring init failed: {e}")))?;
            entry
                .set_password(value.expose_secret())
                .map_err(|e| DomainError::SecretStore(format!("keyring write failed: {e}")))
        })
        .await
        .map_err(|e| DomainError::SecretStore(format!("keyring task failed: {e}")))?
    }

    async fn get_raw(&self, key: String) -> Result<Option<SecretString>, DomainError> {
        let service = self.service.clone();
        tokio::task::spawn_blocking(move || {
            let entry = keyring::Entry::new(&service, &key)
                .map_err(|e| DomainError::SecretStore(format!("keyring init failed: {e}")))?;
            match entry.get_password() {
                Ok(value) => Ok(Some(SecretString::from(value))),
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(e) => Err(DomainError::SecretStore(format!(
                    "keyring read failed: {e}"
                ))),
            }
        })
        .await
        .map_err(|e| DomainError::SecretStore(format!("keyring task failed: {e}")))?
    }

    fn delete_best_effort(&self, key: &str) -> Result<(), DomainError> {
        let entry = self.entry(key)?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(DomainError::SecretStore(format!(
                "keyring delete failed: {e}"
            ))),
        }
    }
}

impl Default for OsKeyringSecretStore {
    fn default() -> Self {
        Self::new(brand::KEYRING_SERVICE)
    }
}

impl fmt::Debug for OsKeyringSecretStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OsKeyringSecretStore")
            .field("service", &self.service)
            .finish()
    }
}

#[async_trait]
impl SecretStorePort for OsKeyringSecretStore {
    async fn set_mac(&self, provider_id: Uuid, mac: &MacAddress) -> Result<(), DomainError> {
        self.set_raw(
            mac_entry_key(provider_id),
            SecretString::from(mac.expose().to_owned()),
        )
        .await
    }

    async fn get_mac(&self, provider_id: Uuid) -> Result<Option<MacAddress>, DomainError> {
        match self.get_raw(mac_entry_key(provider_id)).await? {
            Some(secret) => MacAddress::parse(secret.expose_secret()).map(Some),
            None => Ok(None),
        }
    }

    async fn set_password(
        &self,
        provider_id: Uuid,
        password: &SecretString,
    ) -> Result<(), DomainError> {
        self.set_raw(password_entry_key(provider_id), password.clone())
            .await
    }

    async fn get_password(&self, provider_id: Uuid) -> Result<Option<SecretString>, DomainError> {
        self.get_raw(password_entry_key(provider_id)).await
    }

    async fn set_secret(
        &self,
        provider_id: Uuid,
        kind: ProviderSecretKind,
        value: &SecretString,
    ) -> Result<(), DomainError> {
        self.set_raw(secret_entry_key(provider_id, kind), value.clone())
            .await
    }

    async fn get_secret(
        &self,
        provider_id: Uuid,
        kind: ProviderSecretKind,
    ) -> Result<Option<SecretString>, DomainError> {
        self.get_raw(secret_entry_key(provider_id, kind)).await
    }

    async fn delete_secret(
        &self,
        provider_id: Uuid,
        kind: ProviderSecretKind,
    ) -> Result<(), DomainError> {
        let store = self.clone();
        let key = secret_entry_key(provider_id, kind);
        tokio::task::spawn_blocking(move || store.delete_best_effort(&key))
            .await
            .map_err(|e| DomainError::SecretStore(format!("keyring task failed: {e}")))?
    }

    async fn delete_all_for_provider(&self, provider_id: Uuid) -> Result<(), DomainError> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            for kind in ProviderSecretKind::ALL {
                let _ = store.delete_best_effort(&secret_entry_key(provider_id, kind));
            }
            Ok(())
        })
        .await
        .map_err(|e| DomainError::SecretStore(format!("keyring task failed: {e}")))?
    }

    async fn set_integration_secret(
        &self,
        integration: &str,
        field: &str,
        secret: &SecretString,
    ) -> Result<(), DomainError> {
        self.set_raw(integration_secret_key(integration, field), secret.clone())
            .await
    }

    async fn get_integration_secret(
        &self,
        integration: &str,
        field: &str,
    ) -> Result<Option<SecretString>, DomainError> {
        self.get_raw(integration_secret_key(integration, field))
            .await
    }

    async fn delete_integration_secret(
        &self,
        integration: &str,
        field: &str,
    ) -> Result<(), DomainError> {
        let store = self.clone();
        let key = integration_secret_key(integration, field);
        tokio::task::spawn_blocking(move || store.delete_best_effort(&key))
            .await
            .map_err(|e| DomainError::SecretStore(format!("keyring task failed: {e}")))?
    }
}

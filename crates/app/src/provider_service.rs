//! WHAT: Provider CRUD coordinator spanning SQLite metadata and 6-key vault secrets.
//! WHY:  Prevents orphaned secrets on failed inserts and supports edit-without-reentry patches.
//! FLOW: `ProviderDraft` / `ProviderPatch` -> `SecretStorePort` + `ProviderStorePort`.

use std::sync::Arc;

use app_domain::device_profile::{
    DeviceSecretId, DeviceSecretKind, DeviceSecrets, ProviderSecretKind, SecretPatch,
};
use app_domain::error::DomainError;
use app_domain::ports::{ProviderPatch, ProviderStorePort, SecretStorePort};
use app_domain::provider::{validate_provider_concurrency, ProviderDraft, ProviderProfile};
use app_domain::value_objects::{MacAddress, PortalUrl};
use jiff::Timestamp;
use secrecy::{ExposeSecret, SecretString};
use uuid::Uuid;

pub struct ProviderService {
    store: Arc<dyn ProviderStorePort>,
    secrets: Arc<dyn SecretStorePort>,
}

impl ProviderService {
    #[must_use]
    pub fn new(store: Arc<dyn ProviderStorePort>, secrets: Arc<dyn SecretStorePort>) -> Self {
        Self { store, secrets }
    }

    pub async fn add_provider(&self, draft: ProviderDraft) -> Result<ProviderProfile, DomainError> {
        validate_provider_concurrency(
            draft.max_connections,
            draft.max_concurrent_jobs,
            draft.chunk_size_mb,
        )?;
        draft.device_profile.validate()?;
        draft.device_secrets.validate()?;

        let existing = self.store.list_providers().await?;
        let now = Timestamp::now();
        let id = Uuid::new_v4();
        let has_portal_auth = draft.portal_password.is_some();
        let identity_summary = draft.device_secrets.summary();

        // INVARIANT: Persist secrets before metadata so the store never references missing creds.
        self.persist_initial_secrets(id, &draft).await?;

        let profile = ProviderProfile {
            id,
            name: draft.name,
            portal_url: draft.portal_url,
            allow_insecure_http: draft.allow_insecure_http,
            secret_backend: draft.secret_backend,
            has_portal_auth,
            portal_username: draft.portal_username,
            default_language: draft.default_language,
            default_quality: draft.default_quality,
            default_output_dir: draft.default_output_dir,
            max_connections: draft.max_connections,
            max_concurrent_jobs: draft.max_concurrent_jobs,
            chunk_size_mb: draft.chunk_size_mb,
            device_profile: draft.device_profile,
            identity_summary,
            is_active: existing.is_empty(),
            last_test_status: None,
            last_test_latency_ms: None,
            last_test_message: None,
            last_tested_at: None,
            created_at: now,
            updated_at: now,
        };

        if let Err(err) = self.store.create_provider(&profile).await {
            let _ = self.secrets.delete_all_for_provider(id).await;
            return Err(err);
        }

        Ok(profile)
    }

    async fn persist_initial_secrets(
        &self,
        id: Uuid,
        draft: &ProviderDraft,
    ) -> Result<(), DomainError> {
        self.secrets.set_mac(id, &draft.mac).await?;
        let optional_entries = [
            (ProviderSecretKind::Password, draft.portal_password.as_ref()),
            (
                ProviderSecretKind::SerialNumber,
                draft.device_secrets.serial_number.as_ref(),
            ),
            (
                ProviderSecretKind::DeviceId,
                draft.device_secrets.device_id.as_ref(),
            ),
            (
                ProviderSecretKind::DeviceId2,
                draft.device_secrets.device_id2.as_ref(),
            ),
            (
                ProviderSecretKind::Signature,
                draft.device_secrets.signature.as_ref(),
            ),
        ];
        for (kind, value) in optional_entries {
            if let Some(secret) = value {
                let res = if kind == ProviderSecretKind::Password {
                    self.secrets.set_password(id, secret).await
                } else {
                    self.secrets.set_secret(id, kind, secret).await
                };
                if let Err(err) = res {
                    let _ = self.secrets.delete_all_for_provider(id).await;
                    return Err(err);
                }
            }
        }
        Ok(())
    }

    pub async fn list_providers(&self) -> Result<Vec<ProviderProfile>, DomainError> {
        self.store.list_providers().await
    }

    pub async fn get_provider(&self, id: Uuid) -> Result<ProviderProfile, DomainError> {
        self.store.get_provider(id).await
    }

    pub async fn update_metadata(
        &self,
        id: Uuid,
        patch: ProviderPatch,
    ) -> Result<ProviderProfile, DomainError> {
        self.update_provider(id, patch).await
    }

    /// Updates metadata and applies tri-state `SecretPatch`es while keeping blank secrets intact.
    pub async fn update_provider(
        &self,
        id: Uuid,
        mut patch: ProviderPatch,
    ) -> Result<ProviderProfile, DomainError> {
        if matches!(patch.mac, SecretPatch::Clear) {
            return Err(DomainError::InvalidProviderSetting(
                "MAC address cannot be cleared".to_owned(),
            ));
        }
        if let Some(profile) = &patch.device_profile {
            profile.validate()?;
        }
        validate_secret_patch(&patch.mac, None)?;
        validate_secret_patch(&patch.serial_number, Some(DeviceSecretKind::SerialNumber))?;
        validate_secret_patch(&patch.device_id, Some(DeviceSecretKind::DeviceId))?;
        validate_secret_patch(&patch.device_id2, Some(DeviceSecretKind::DeviceId2))?;
        validate_secret_patch(&patch.signature, Some(DeviceSecretKind::Signature))?;

        let has_secret_changes = [
            &patch.mac,
            &patch.portal_password,
            &patch.serial_number,
            &patch.device_id,
            &patch.device_id2,
            &patch.signature,
        ]
        .iter()
        .any(|p| !matches!(p, SecretPatch::Keep));

        if !has_secret_changes {
            return self.store.update_provider(id, &patch).await;
        }

        let current = self.store.get_provider(id).await?;
        let mut summary = current.identity_summary;
        let mut has_auth = current.has_portal_auth;

        let snapshot = self.snapshot_touched_secrets(id, &patch).await?;
        if let Err(err) = self
            .apply_secret_patches(id, &patch, &mut has_auth, &mut summary)
            .await
        {
            self.restore_secret_snapshot(id, &snapshot).await;
            return Err(err);
        }

        patch.has_portal_auth = Some(has_auth);
        patch.identity_summary = Some(summary);
        match self.store.update_provider(id, &patch).await {
            Ok(updated) => Ok(updated),
            Err(err) => {
                // WHY: Keep SQLite flags and OS vault in sync if the DB update fails.
                self.restore_secret_snapshot(id, &snapshot).await;
                Err(err)
            }
        }
    }

    async fn snapshot_touched_secrets(
        &self,
        id: Uuid,
        patch: &ProviderPatch,
    ) -> Result<SecretRollbackSnapshot, DomainError> {
        let prev_mac = if matches!(patch.mac, SecretPatch::Keep) {
            None
        } else {
            self.secrets.get_mac(id).await?
        };
        let mut prev_opt = Vec::new();
        for (kind, field) in [
            (ProviderSecretKind::Password, &patch.portal_password),
            (ProviderSecretKind::SerialNumber, &patch.serial_number),
            (ProviderSecretKind::DeviceId, &patch.device_id),
            (ProviderSecretKind::DeviceId2, &patch.device_id2),
            (ProviderSecretKind::Signature, &patch.signature),
        ] {
            if !matches!(field, SecretPatch::Keep) {
                let old = if kind == ProviderSecretKind::Password {
                    self.secrets.get_password(id).await?
                } else {
                    self.secrets.get_secret(id, kind).await?
                };
                prev_opt.push((kind, old));
            }
        }
        Ok(SecretRollbackSnapshot { prev_mac, prev_opt })
    }

    async fn apply_secret_patches(
        &self,
        id: Uuid,
        patch: &ProviderPatch,
        has_auth: &mut bool,
        summary: &mut app_domain::device_profile::DeviceIdentitySummary,
    ) -> Result<(), DomainError> {
        self.apply_mac_patch(id, &patch.mac).await?;
        apply_opt_secret_flag(
            self.secrets.as_ref(),
            id,
            ProviderSecretKind::Password,
            &patch.portal_password,
            has_auth,
        )
        .await?;
        apply_opt_secret_flag(
            self.secrets.as_ref(),
            id,
            ProviderSecretKind::SerialNumber,
            &patch.serial_number,
            &mut summary.has_serial_number,
        )
        .await?;
        apply_opt_secret_flag(
            self.secrets.as_ref(),
            id,
            ProviderSecretKind::DeviceId,
            &patch.device_id,
            &mut summary.has_device_id,
        )
        .await?;
        apply_opt_secret_flag(
            self.secrets.as_ref(),
            id,
            ProviderSecretKind::DeviceId2,
            &patch.device_id2,
            &mut summary.has_device_id2,
        )
        .await?;
        apply_opt_secret_flag(
            self.secrets.as_ref(),
            id,
            ProviderSecretKind::Signature,
            &patch.signature,
            &mut summary.has_signature,
        )
        .await?;
        Ok(())
    }

    async fn restore_secret_snapshot(&self, id: Uuid, snapshot: &SecretRollbackSnapshot) {
        if let Some(old_mac) = &snapshot.prev_mac {
            let _ = self.secrets.set_mac(id, old_mac).await;
        }
        for (kind, old_val) in &snapshot.prev_opt {
            match old_val {
                Some(secret) if *kind == ProviderSecretKind::Password => {
                    let _ = self.secrets.set_password(id, secret).await;
                }
                Some(secret) => {
                    let _ = self.secrets.set_secret(id, *kind, secret).await;
                }
                None => {
                    let _ = self.secrets.delete_secret(id, *kind).await;
                }
            }
        }
    }

    async fn apply_mac_patch(&self, id: Uuid, patch: &SecretPatch) -> Result<(), DomainError> {
        if let SecretPatch::Replace(raw) = patch {
            let mac = MacAddress::parse(raw.expose_secret())?;
            self.secrets.set_mac(id, &mac).await?;
        }
        Ok(())
    }

    pub async fn load_runtime_credentials(
        &self,
        id: Uuid,
    ) -> Result<
        (
            ProviderProfile,
            MacAddress,
            Option<SecretString>,
            DeviceSecrets,
        ),
        DomainError,
    > {
        let profile = self.store.get_provider(id).await?;
        let mac = self
            .secrets
            .get_mac(id)
            .await?
            .ok_or_else(|| DomainError::SecretStore("missing saved MAC address".to_owned()))?;
        let password = self.secrets.get_password(id).await?;
        let device_secrets = DeviceSecrets {
            serial_number: self
                .secrets
                .get_secret(id, ProviderSecretKind::SerialNumber)
                .await?,
            device_id: self
                .secrets
                .get_secret(id, ProviderSecretKind::DeviceId)
                .await?,
            device_id2: self
                .secrets
                .get_secret(id, ProviderSecretKind::DeviceId2)
                .await?,
            signature: self
                .secrets
                .get_secret(id, ProviderSecretKind::Signature)
                .await?,
        };
        Ok((profile, mac, password, device_secrets))
    }

    /// Merges optional non-persisted edits over stored profile/secrets for live testing.
    pub async fn build_test_draft(
        &self,
        id: Uuid,
        patch_override: Option<ProviderPatch>,
    ) -> Result<ProviderDraft, DomainError> {
        let (mut profile, mut mac, mut password, mut device_secrets) =
            self.load_runtime_credentials(id).await?;
        if let Some(patch) = patch_override {
            apply_patch_in_memory(
                &mut profile,
                &mut mac,
                &mut password,
                &mut device_secrets,
                patch,
            )?;
        }
        Ok(ProviderDraft {
            name: profile.name,
            portal_url: profile.portal_url,
            allow_insecure_http: profile.allow_insecure_http,
            secret_backend: profile.secret_backend,
            mac,
            portal_username: profile.portal_username,
            portal_password: password,
            default_language: profile.default_language,
            default_quality: profile.default_quality,
            default_output_dir: profile.default_output_dir,
            max_connections: profile.max_connections,
            max_concurrent_jobs: profile.max_concurrent_jobs,
            chunk_size_mb: profile.chunk_size_mb,
            device_profile: profile.device_profile,
            device_secrets,
        })
    }

    pub async fn set_active_provider(&self, id: Uuid) -> Result<(), DomainError> {
        self.store.set_active_provider(id).await
    }

    pub async fn delete_provider(&self, id: Uuid) -> Result<(), DomainError> {
        self.store.delete_provider(id).await?;
        let _ = self.secrets.delete_all_for_provider(id).await;
        Ok(())
    }
}

fn validate_secret_patch(
    patch: &SecretPatch,
    kind: Option<DeviceSecretKind>,
) -> Result<(), DomainError> {
    if let SecretPatch::Replace(raw) = patch {
        match kind {
            Some(k) => {
                let _ = DeviceSecretId::parse(raw.expose_secret(), k.max_len())?;
            }
            None => {
                let _ = MacAddress::parse(raw.expose_secret())?;
            }
        }
    }
    Ok(())
}

async fn apply_opt_secret_flag(
    secrets: &dyn SecretStorePort,
    id: Uuid,
    kind: ProviderSecretKind,
    patch: &SecretPatch,
    flag: &mut bool,
) -> Result<(), DomainError> {
    match patch {
        SecretPatch::Keep => {}
        SecretPatch::Replace(val) => {
            if kind == ProviderSecretKind::Password {
                secrets.set_password(id, val).await?;
            } else {
                secrets.set_secret(id, kind, val).await?;
            }
            *flag = true;
        }
        SecretPatch::Clear => {
            secrets.delete_secret(id, kind).await?;
            *flag = false;
        }
    }
    Ok(())
}

fn apply_patch_in_memory(
    profile: &mut ProviderProfile,
    mac: &mut MacAddress,
    password: &mut Option<SecretString>,
    device_secrets: &mut DeviceSecrets,
    patch: ProviderPatch,
) -> Result<(), DomainError> {
    if let Some(name) = patch.name {
        profile.name = name;
    }
    if let Some(allow_http) = patch.allow_insecure_http {
        profile.allow_insecure_http = allow_http;
    }
    if let Some(url) = patch.portal_url {
        profile.portal_url = PortalUrl::parse(url.as_str(), profile.allow_insecure_http)?;
    }
    if let Some(user) = patch.portal_username {
        profile.portal_username = user;
    }
    if let Some(dp) = patch.device_profile {
        dp.validate()?;
        profile.device_profile = dp;
    }
    match patch.mac {
        SecretPatch::Replace(raw) => {
            *mac = MacAddress::parse(raw.expose_secret())?;
        }
        SecretPatch::Clear => {
            return Err(DomainError::InvalidProviderSetting(
                "MAC address cannot be cleared".to_owned(),
            ));
        }
        SecretPatch::Keep => {}
    }
    apply_mem_secret(password, patch.portal_password);
    apply_mem_secret(&mut device_secrets.serial_number, patch.serial_number);
    apply_mem_secret(&mut device_secrets.device_id, patch.device_id);
    apply_mem_secret(&mut device_secrets.device_id2, patch.device_id2);
    apply_mem_secret(&mut device_secrets.signature, patch.signature);
    device_secrets.validate()?;
    profile.identity_summary = device_secrets.summary();
    Ok(())
}

fn apply_mem_secret(slot: &mut Option<SecretString>, patch: SecretPatch) {
    match patch {
        SecretPatch::Keep => {}
        SecretPatch::Replace(val) => *slot = Some(val),
        SecretPatch::Clear => *slot = None,
    }
}

struct SecretRollbackSnapshot {
    prev_mac: Option<MacAddress>,
    prev_opt: Vec<(ProviderSecretKind, Option<SecretString>)>,
}

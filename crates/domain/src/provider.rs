//! WHAT: Provider profiles, secret-redacted drafts, and connection diagnostic types.
//! WHY:  Splits non-secret SQLite metadata from vault credentials and models live probes.
//! FLOW: User provider form -> `ProviderDraft` -> `ProviderProfile` + `ConnectionReport`.

use std::fmt;
use std::path::PathBuf;

use jiff::Timestamp;
use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::device_profile::{DeviceIdentitySummary, DeviceProfile, DeviceSecrets};
use crate::error::DomainError;
use crate::value_objects::{MacAddress, PortalUrl, QualityHeight};

pub const DEFAULT_MAX_CONNECTIONS: u8 = 4;
pub const DEFAULT_MAX_CONCURRENT_JOBS: u8 = 1;
pub const DEFAULT_CHUNK_SIZE_MB: u8 = 4;

/// Validates per-provider download concurrency bounds to prevent account throttling.
pub fn validate_provider_concurrency(
    max_connections: u8,
    max_concurrent_jobs: u8,
    chunk_size_mb: u8,
) -> Result<(), DomainError> {
    if !(1..=16).contains(&max_connections) {
        return Err(DomainError::InvalidProviderSetting(
            "max_connections must be in 1..=16".to_owned(),
        ));
    }
    if !(1..=4).contains(&max_concurrent_jobs) {
        return Err(DomainError::InvalidProviderSetting(
            "max_concurrent_jobs must be in 1..=4".to_owned(),
        ));
    }
    if !(1..=16).contains(&chunk_size_mb) {
        return Err(DomainError::InvalidProviderSetting(
            "chunk_size_mb must be in 1..=16".to_owned(),
        ));
    }
    Ok(())
}

/// Where a provider's credentials (MAC and optional password) are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SecretBackend {
    #[default]
    Keyring,
    Memory,
}

impl SecretBackend {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Keyring => "keyring",
            Self::Memory => "memory",
        }
    }
}

/// Outcome of the most recent persisted connection diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TestStatus {
    Ok,
    Failed,
}

impl TestStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Failed => "failed",
        }
    }
}

/// Non-secret provider metadata persisted in SQLite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderProfile {
    pub id: Uuid,
    pub name: String,
    pub portal_url: PortalUrl,
    pub allow_insecure_http: bool,
    pub secret_backend: SecretBackend,
    pub has_portal_auth: bool,
    pub portal_username: Option<String>,
    pub default_language: Option<String>,
    pub default_quality: QualityHeight,
    pub default_output_dir: Option<PathBuf>,
    pub max_connections: u8,
    pub max_concurrent_jobs: u8,
    pub chunk_size_mb: u8,
    pub device_profile: DeviceProfile,
    pub identity_summary: DeviceIdentitySummary,
    pub is_active: bool,
    pub last_test_status: Option<TestStatus>,
    pub last_test_latency_ms: Option<u64>,
    pub last_test_message: Option<String>,
    pub last_tested_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// Editable provider input carrying secret credentials in redacted memory wrappers.
#[derive(Clone)]
pub struct ProviderDraft {
    pub name: String,
    pub portal_url: PortalUrl,
    pub allow_insecure_http: bool,
    pub secret_backend: SecretBackend,
    pub mac: MacAddress,
    pub portal_username: Option<String>,
    pub portal_password: Option<SecretString>,
    pub default_language: Option<String>,
    pub default_quality: QualityHeight,
    pub default_output_dir: Option<PathBuf>,
    pub max_connections: u8,
    pub max_concurrent_jobs: u8,
    pub chunk_size_mb: u8,
    pub device_profile: DeviceProfile,
    pub device_secrets: DeviceSecrets,
}

impl fmt::Debug for ProviderDraft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderDraft")
            .field("name", &self.name)
            .field("portal_url", &self.portal_url)
            .field("allow_insecure_http", &self.allow_insecure_http)
            .field("secret_backend", &self.secret_backend)
            .field("mac", &self.mac)
            .field("portal_username", &self.portal_username)
            .field(
                "portal_password",
                &self.portal_password.as_ref().map(|_| "[REDACTED]"),
            )
            .field("default_language", &self.default_language)
            .field("default_quality", &self.default_quality)
            .field("default_output_dir", &self.default_output_dir)
            .field("max_connections", &self.max_connections)
            .field("max_concurrent_jobs", &self.max_concurrent_jobs)
            .field("chunk_size_mb", &self.chunk_size_mb)
            .field("device_profile", &self.device_profile)
            .field("device_secrets", &self.device_secrets)
            .finish()
    }
}

/// Ordered stages of the live 5-step Test Connection pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DiagnosticStage {
    EndpointValidation,
    NetworkReachability,
    StbHandshake,
    ProfileAndAuth,
    CatalogProbe,
}

impl DiagnosticStage {
    pub const ALL: [Self; 5] = [
        Self::EndpointValidation,
        Self::NetworkReachability,
        Self::StbHandshake,
        Self::ProfileAndAuth,
        Self::CatalogProbe,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::EndpointValidation => "Endpoint & Policy Validation",
            Self::NetworkReachability => "Network Reachability & Redirect Guard",
            Self::StbHandshake => "STB Handshake & Session Token",
            Self::ProfileAndAuth => "Device Profile & Auth Verification",
            Self::CatalogProbe => "VOD Catalog Probe",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiagnosticStatus {
    Pending,
    Running,
    Passed,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticStepUpdate {
    pub stage: DiagnosticStage,
    pub status: DiagnosticStatus,
    pub latency_ms: Option<u64>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionReport {
    pub overall_status: TestStatus,
    pub total_latency_ms: u64,
    pub summary: String,
    pub steps: Vec<DiagnosticStepUpdate>,
}

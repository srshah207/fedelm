//! WHAT: Typed, secret-safe error enum shared across all hexagonal layers.
//! WHY:  Gives callers actionable errors without ever leaking MACs, passwords, or tokens.
//! FLOW: Validation/adapter failures -> `DomainError` -> Formatted UI/CLI messages.

use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DomainError {
    #[error("invalid MAC address format (expected XX:XX:XX:XX:XX:XX)")]
    InvalidMacAddress,

    #[error("invalid portal URL: {0}")]
    InvalidPortalUrl(String),

    #[error("invalid media URL: {0}")]
    InvalidMediaUrl(String),

    #[error("invalid episode selection: {0}")]
    InvalidEpisodeSelection(String),

    #[error("invalid quality height: {0} (expected 1..=8640)")]
    InvalidQualityHeight(u32),

    #[error("invalid custom media identifier (expected positive integer)")]
    InvalidCustomId,

    #[error("invalid create_link URL: {0}")]
    InvalidCreateLinkUrl(String),

    #[error("invalid HLS manifest: {0}")]
    InvalidHlsManifest(String),

    #[error("unsupported HLS feature: {0}")]
    UnsupportedHlsFeature(String),

    #[error("no media file matched requested language/quality; available: {available:?}")]
    NoMatchingMediaFile { available: Vec<String> },

    #[error("multiple media files matched requested language/quality; available: {available:?}")]
    AmbiguousMediaFile { available: Vec<String> },

    #[error("provider name already exists: {0}")]
    DuplicateProviderName(String),

    #[error("provider not found: {0}")]
    ProviderNotFound(String),

    #[error("portal attempted unexpected HTTP redirect ({status})")]
    PortalRedirected { status: u16 },

    #[error("portal authorization failed or session expired")]
    Unauthorized,

    #[error("portal requires second-step account authentication")]
    RequiresAccountAuth,

    #[error("portal refused device profile: {0}")]
    ProfileRefused(String),

    #[error("storage error: {0}")]
    Storage(String),

    #[error("secret store error: {0}")]
    SecretStore(String),

    #[error("network error: {0}")]
    Network(String),

    #[error("protocol error: {0}")]
    Protocol(String),

    #[error("external tool missing: {0}")]
    ExternalToolMissing(String),

    #[error("remux failed: {0}")]
    MuxFailed(String),

    #[error("output verification failed: {0}")]
    VerificationFailed(String),

    #[error("operation cancelled")]
    Cancelled,

    #[error("download paused ({downloaded_bytes} bytes saved)")]
    Paused {
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
        resumable: bool,
    },

    #[error("download job is already active: {0}")]
    JobAlreadyActive(String),

    #[error("incomplete catalog response: {0}")]
    IncompleteCatalog(String),

    #[error("duplicate episode number detected: {0}")]
    DuplicateEpisode(u32),

    #[error("response exceeded safety limit ({limit_bytes} bytes)")]
    ResponseTooLarge { limit_bytes: u64 },

    #[error("incomplete download (expected {expected} bytes, received {received})")]
    IncompleteDownload { expected: u64, received: u64 },

    #[error("server did not honor byte range request")]
    RangeNotHonored,

    #[error("invalid Content-Range header: {0}")]
    InvalidContentRange(String),

    #[error("rate limited by server (HTTP {status})")]
    RateLimited {
        status: u16,
        retry_after_secs: Option<u64>,
    },

    #[error("invalid media segment: {0}")]
    InvalidSegment(String),

    #[error("target file already exists: {0}")]
    TargetAlreadyExists(String),

    #[error("FFmpeg/FFprobe missing: {0}")]
    MissingFfmpeg(String),

    #[error("invalid provider setting: {0}")]
    InvalidProviderSetting(String),

    #[error("invalid subtitle: {0}")]
    InvalidSubtitle(String),

    #[error("subtitle provider error: {0}")]
    SubtitleProvider(String),

    #[error("checksum mismatch: {0}")]
    ChecksumMismatch(String),

    #[error("update error: {0}")]
    Update(String),
}

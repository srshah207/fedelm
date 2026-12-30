//! WHAT: Single source of truth for all product branding strings and OS identifiers.
//! WHY:  Lets final rebranding happen in two files (`brand.rs` and `crates/cli/Cargo.toml`).
//! FLOW: Compile-time constants -> Paths, keyring service, CLI metadata, and TUI titlebar.

// GOTCHA: Changing `ORG_NAME`, `APP_SLUG`, `DB_FILENAME`, or `KEYRING_SERVICE` after users
// save real providers alters storage/keychain lookup paths; add a migration helper first.

pub const APP_NAME: &str = "Fedelm";
pub const APP_SLUG: &str = "fedelm";
pub const ORG_QUALIFIER: &str = "dev";
pub const ORG_NAME: &str = "fedelm";
pub const KEYRING_SERVICE: &str = "dev.fedelm.app";
pub const DB_FILENAME: &str = "fedelm.db";
pub const LOG_FILENAME: &str = "fedelm.log";
pub const APP_TAGLINE: &str = "Portal VOD Browser & Archiver";

/// Runtime-passable view of the active brand constants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrandInfo {
    pub name: &'static str,
    pub slug: &'static str,
    pub org_qualifier: &'static str,
    pub org_name: &'static str,
    pub keyring_service: &'static str,
    pub db_filename: &'static str,
    pub log_filename: &'static str,
    pub tagline: &'static str,
}

impl BrandInfo {
    #[must_use]
    pub const fn current() -> Self {
        Self {
            name: APP_NAME,
            slug: APP_SLUG,
            org_qualifier: ORG_QUALIFIER,
            org_name: ORG_NAME,
            keyring_service: KEYRING_SERVICE,
            db_filename: DB_FILENAME,
            log_filename: LOG_FILENAME,
            tagline: APP_TAGLINE,
        }
    }
}

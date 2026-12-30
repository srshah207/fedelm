//! WHAT: Tests for the centralized brand identity constants.
//! WHY:  Guarantees rebranding stays a single-file edit with valid OS identifiers.
//! FLOW: Brand constants -> Format & derivation assertions.

use app_domain::brand::{
    BrandInfo, APP_NAME, APP_SLUG, APP_TAGLINE, DB_FILENAME, KEYRING_SERVICE, LOG_FILENAME,
    ORG_NAME, ORG_QUALIFIER,
};

#[test]
fn slug_is_lowercase_ascii_kebab_case() {
    assert_ne!(APP_SLUG, "");
    assert!(APP_SLUG
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'));
    assert!(!APP_SLUG.starts_with('-') && !APP_SLUG.ends_with('-'));
}

#[test]
fn filenames_and_keyring_service_derive_from_brand() {
    assert_eq!(DB_FILENAME, format!("{APP_SLUG}.db"));
    assert_eq!(LOG_FILENAME, format!("{APP_SLUG}.log"));
    assert!(KEYRING_SERVICE.starts_with(&format!("{ORG_QUALIFIER}.{ORG_NAME}.")));
    assert_ne!(APP_NAME.trim(), "");
    assert_ne!(APP_TAGLINE.trim(), "");
}

#[test]
fn brand_info_snapshot_matches_constants() {
    let info = BrandInfo::current();
    assert_eq!(info.name, APP_NAME);
    assert_eq!(info.slug, APP_SLUG);
    assert_eq!(info.org_qualifier, ORG_QUALIFIER);
    assert_eq!(info.org_name, ORG_NAME);
    assert_eq!(info.keyring_service, KEYRING_SERVICE);
    assert_eq!(info.db_filename, DB_FILENAME);
    assert_eq!(info.log_filename, LOG_FILENAME);
    assert_eq!(info.tagline, APP_TAGLINE);
}

//! WHAT: Tests for OS-native data and cache path resolution driven by `brand`.
//! WHY:  Ensures zero hardcoded brand names appear in persistence or logging paths.
//! FLOW: `AppPaths::resolve()` -> Inspect DB/log path components against `brand` constants.

use app_domain::brand::{APP_SLUG, DB_FILENAME, LOG_FILENAME};
use app_infra::paths::AppPaths;

#[test]
fn app_paths_use_brand_constants() {
    let paths = AppPaths::resolve().unwrap();
    let db = paths.db_path();
    let log = paths.log_path();

    assert_eq!(db.file_name().and_then(|n| n.to_str()), Some(DB_FILENAME));
    assert_eq!(log.file_name().and_then(|n| n.to_str()), Some(LOG_FILENAME));
    assert!(db.to_string_lossy().to_ascii_lowercase().contains(APP_SLUG));
    assert!(log
        .to_string_lossy()
        .to_ascii_lowercase()
        .contains(APP_SLUG));
}

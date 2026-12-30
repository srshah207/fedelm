//! WHAT: Cross-OS data, log, and download directory resolution driven strictly by `brand`.
//! WHY:  Keeps OS path conventions consistent and makes final rebranding a two-file edit.
//! FLOW: `app_domain::brand` constants -> `directories::{ProjectDirs, UserDirs}` -> Paths.

use std::path::{Path, PathBuf};

use app_domain::brand;
use app_domain::error::DomainError;
use directories::{ProjectDirs, UserDirs};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    data_local_dir: PathBuf,
    cache_dir: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Result<Self, DomainError> {
        let dirs = ProjectDirs::from(brand::ORG_QUALIFIER, brand::ORG_NAME, brand::APP_SLUG)
            .ok_or_else(|| {
                DomainError::Storage("unable to resolve OS application directories".to_owned())
            })?;

        Ok(Self {
            data_local_dir: dirs.data_local_dir().to_path_buf(),
            cache_dir: dirs.cache_dir().to_path_buf(),
        })
    }

    #[must_use]
    pub fn data_local_dir(&self) -> &Path {
        &self.data_local_dir
    }

    #[must_use]
    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    #[must_use]
    pub fn db_path(&self) -> PathBuf {
        self.data_local_dir.join(brand::DB_FILENAME)
    }

    #[must_use]
    pub fn log_path(&self) -> PathBuf {
        self.cache_dir.join(brand::LOG_FILENAME)
    }

    #[must_use]
    pub fn log_dir(&self) -> PathBuf {
        self.cache_dir.join("logs")
    }
}

/// Resolves and creates the OS rolling-log directory.
pub fn log_dir() -> Result<PathBuf, DomainError> {
    let dir = AppPaths::resolve()?.log_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|e| DomainError::Storage(format!("create log dir failed: {e}")))?;
    Ok(dir)
}

/// Resolves the default user SQLite database path.
pub fn db_path() -> Result<PathBuf, DomainError> {
    Ok(AppPaths::resolve()?.db_path())
}

/// Resolves the user's Downloads directory with Desktop/cwd fallback.
#[must_use]
pub fn default_download_dir() -> PathBuf {
    UserDirs::new()
        .and_then(|d| {
            d.download_dir()
                .or_else(|| d.desktop_dir())
                .map(Path::to_path_buf)
        })
        .unwrap_or_else(|| PathBuf::from("."))
}

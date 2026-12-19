//! Service status and error types.

use rstxt_core::registry::{self};

use crate::config::{self};
use crate::scanner::{
    ReextractError, ScanError, ScanProgress,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceStatus {
    /// No roots configured: nothing running.
    Idle,
    /// A scan is in flight (initial, scheduled, or on-demand).
    Scanning(ScanProgress),
    /// No scan running; file watching is active.
    Watching,
    /// No scan running and the file watcher is switched off (票 #99): only the
    /// periodic scan and the manual trigger update the index.
    WatchingOff,
}

#[derive(Debug)]
pub enum ServiceError {
    Io(std::io::Error),
    Index(tantivy::TantivyError),
    Registry(registry::Error),
    Config(config::ConfigError),
}

impl std::fmt::Display for ServiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ServiceError::Io(e) => write!(f, "io: {e}"),
            ServiceError::Index(e) => write!(f, "index: {e}"),
            ServiceError::Registry(e) => write!(f, "registry: {e}"),
            ServiceError::Config(e) => write!(f, "config: {e}"),
        }
    }
}

impl std::error::Error for ServiceError {}

/// #130: why a single-file unlock attempt did not complete.
#[derive(Debug)]
pub enum UnlockError {
    /// A scan owns the scanner; unlocking while it runs could interleave with
    /// the walk. The UI asks the user to retry after the scan.
    Busy,
    /// The password did not verify — nothing recorded, state untouched.
    WrongPassword,
    /// Internal failure (registry/index).
    Service(ServiceError),
}

impl std::fmt::Display for UnlockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UnlockError::Busy => write!(f, "a scan is running"),
            UnlockError::WrongPassword => write!(f, "wrong password"),
            UnlockError::Service(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for UnlockError {}

impl From<ReextractError> for UnlockError {
    fn from(e: ReextractError) -> Self {
        match e {
            ReextractError::WrongPassword => UnlockError::WrongPassword,
            ReextractError::Scan(ScanError::Registry(re)) => {
                UnlockError::Service(ServiceError::Registry(re))
            }
            ReextractError::Scan(ScanError::Index(te)) => {
                UnlockError::Service(ServiceError::Index(te))
            }
        }
    }
}

/// #173: why re-parsing an entire 未索引文件 group did not complete. `Busy`
/// is the explicit non-blocking answer: a scan owns the scanner mutex, so the
/// batch never waits on it and never silently reads back an empty file list.
#[derive(Debug)]
pub enum ReparseError {
    /// A scan owns the scanner; retry after it finishes.
    Busy,
    /// Internal failure (registry/index).
    Service(ServiceError),
}

impl std::fmt::Display for ReparseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReparseError::Busy => write!(f, "a scan is running"),
            ReparseError::Service(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ReparseError {}

impl From<ScanError> for ReparseError {
    fn from(e: ScanError) -> Self {
        match e {
            ScanError::Registry(re) => ReparseError::Service(ServiceError::Registry(re)),
            ScanError::Index(te) => ReparseError::Service(ServiceError::Index(te)),
        }
    }
}

impl From<std::io::Error> for ServiceError {
    fn from(e: std::io::Error) -> Self {
        ServiceError::Io(e)
    }
}
impl From<tantivy::TantivyError> for ServiceError {
    fn from(e: tantivy::TantivyError) -> Self {
        ServiceError::Index(e)
    }
}
impl From<registry::Error> for ServiceError {
    fn from(e: registry::Error) -> Self {
        ServiceError::Registry(e)
    }
}
impl From<config::ConfigError> for ServiceError {
    fn from(e: config::ConfigError) -> Self {
        ServiceError::Config(e)
    }
}

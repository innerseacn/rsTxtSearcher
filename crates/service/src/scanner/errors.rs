//! Scanner error types and their conversions.

#[derive(Debug)]
pub enum ScanError {
    Registry(rstxt_core::registry::Error),
    Index(tantivy::TantivyError),
}

/// Why a forced single-file re-extract (#130) did not complete. `WrongPassword`
/// is the ticket's dedicated semantic: nothing was recorded and the file's
/// 加密 state in meta.db is untouched — never folded into a parse failure.
#[derive(Debug)]
pub enum ReextractError {
    /// The supplied password did not verify against the container's verifier.
    WrongPassword,
    /// Internal scan failure (registry/SQL/Tantivy).
    Scan(ScanError),
}

impl std::fmt::Display for ReextractError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReextractError::WrongPassword => write!(f, "wrong password"),
            ReextractError::Scan(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ReextractError {}

impl From<ScanError> for ReextractError {
    fn from(e: ScanError) -> Self {
        ReextractError::Scan(e)
    }
}

impl From<rstxt_core::registry::Error> for ReextractError {
    fn from(e: rstxt_core::registry::Error) -> Self {
        ReextractError::Scan(ScanError::Registry(e))
    }
}

impl From<tantivy::TantivyError> for ReextractError {
    fn from(e: tantivy::TantivyError) -> Self {
        ReextractError::Scan(ScanError::Index(e))
    }
}

/// What [`Scanner::extract_and_store`] can fail with, split so the unlock
/// path can answer "wrong password" without inventing a scan error.
pub(super) enum StoreError {
    WrongPassword,
    Scan(ScanError),
}

impl StoreError {
    /// One unambiguous constructor for every `map_err` site (the plain
    /// `From` impls are ambiguous between ScanError/registry/Tantivy).
    pub(super) fn scan(e: impl Into<ScanError>) -> Self {
        StoreError::Scan(e.into())
    }

    /// The scan-path reading of a store failure.
    ///
    /// update_if_changed calls extract_and_store with password = None, and
    /// that variant only exists on the explicit-password path, so the
    /// WrongPassword arm is unreachable from here. It is kept (rather than
    /// unreachable!) so a stray variant still lands as an internal scan
    /// error instead of a panic or a bogus parse failure.
    pub(super) fn into_scan_error(self) -> ScanError {
        match self {
            StoreError::Scan(e) => e,
            StoreError::WrongPassword => ScanError::Registry(rstxt_core::registry::Error::Io(
                std::io::Error::other("WrongPassword outside the unlock path"),
            )),
        }
    }
}

impl From<StoreError> for ReextractError {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::WrongPassword => ReextractError::WrongPassword,
            StoreError::Scan(e) => ReextractError::Scan(e),
        }
    }
}

impl std::fmt::Display for ScanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScanError::Registry(e) => write!(f, "registry: {e}"),
            ScanError::Index(e) => write!(f, "index: {e}"),
        }
    }
}

impl std::error::Error for ScanError {}

impl From<rstxt_core::registry::Error> for ScanError {
    fn from(e: rstxt_core::registry::Error) -> Self {
        ScanError::Registry(e)
    }
}

impl From<tantivy::TantivyError> for ScanError {
    fn from(e: tantivy::TantivyError) -> Self {
        ScanError::Index(e)
    }
}

//! CLI failures and their exit codes.

use okf_core::CoreError;
use okf_search::SearchError;
use okf_store::StoreError;

/// Exit code for runtime, usage, parse, I/O, and configuration errors.
pub(crate) const EXIT_ERROR: u8 = 2;
/// Exit code for `okf read --require-fresh` refusing a stale or deprecated concept.
pub(crate) const EXIT_FRESHNESS_BLOCKED: u8 = 3;

#[derive(Debug, thiserror::Error)]
pub(crate) enum CliError {
    #[error(transparent)]
    Core(#[from] CoreError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Search(#[from] SearchError),
    #[error("{0}")]
    Usage(String),
    #[error("failed to encode JSON: {0}")]
    Json(#[from] serde_json::Error),
}

impl CliError {
    pub(crate) fn exit_code(&self) -> u8 {
        match self {
            Self::Search(SearchError::FreshnessGateBlocked { .. }) => EXIT_FRESHNESS_BLOCKED,
            _ => EXIT_ERROR,
        }
    }

    /// Stable `snake_case` identifier for `--json` error output.
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::Core(_) => "invalid_input",
            Self::Store(StoreError::BundleNotFound { .. }) => "bundle_not_found",
            Self::Store(_) => "store",
            Self::Search(err) => match err {
                SearchError::Store(StoreError::BundleNotFound { .. }) => "bundle_not_found",
                SearchError::Store(_) => "store",
                SearchError::InvalidPattern { .. } => "invalid_pattern",
                SearchError::Search { .. } => "search",
                SearchError::NotFound { .. } => "not_found",
                SearchError::NotAConcept { .. } => "not_a_concept",
                SearchError::FreshnessGateBlocked { .. } => "freshness_gate_blocked",
                SearchError::SectionNotFound { .. } => "section_not_found",
                SearchError::AmbiguousSection { .. } => "ambiguous_section",
            },
            Self::Usage(_) => "usage",
            Self::Json(_) => "json",
        }
    }
}

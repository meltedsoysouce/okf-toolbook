//! Errors returned by `okf-search`.

use okf_core::BundleRelPath;
use okf_store::StoreError;

/// A search, list, or read failure.
#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    /// Filesystem, configuration, path, or glob error from `okf-store`.
    #[error(transparent)]
    Store(#[from] StoreError),

    /// The grep pattern does not compile.
    #[error("invalid pattern `{pattern}`: {message}")]
    InvalidPattern {
        /// The pattern as given.
        pattern: String,
        /// The regex engine's explanation.
        message: String,
    },

    /// `grep-searcher` failed while searching one file.
    #[error("search failed in `{path}`: {message}")]
    Search {
        /// The file being searched.
        path: BundleRelPath,
        /// The underlying error.
        message: String,
    },

    /// No file matches the requested target (tried with and without `.md`).
    #[error("no concept or file named `{target}` in the bundle")]
    NotFound {
        /// The target as given.
        target: String,
    },

    /// The target is a reserved or unmanaged file, not a concept.
    #[error("`{path}` is not a concept (reserved or unmanaged Markdown)")]
    NotAConcept {
        /// The resolved path.
        path: BundleRelPath,
    },

    /// `--require-fresh` refused a stale, malformed-deadline, or deprecated concept.
    #[error("`{path}` blocked by --require-fresh: {reason}")]
    FreshnessGateBlocked {
        /// The concept that failed the gate.
        path: BundleRelPath,
        /// Why it failed.
        reason: String,
    },

    /// No heading matches the requested section.
    #[error("no section matching `{section}` in `{path}`")]
    SectionNotFound {
        /// The concept searched.
        path: BundleRelPath,
        /// The section as requested.
        section: String,
    },

    /// More than one heading contains the requested section text.
    #[error("section `{section}` is ambiguous in `{path}`; candidates: {}", candidates.join(", "))]
    AmbiguousSection {
        /// The concept searched.
        path: BundleRelPath,
        /// The section as requested.
        section: String,
        /// Titles of every matching heading.
        candidates: Vec<String>,
    },
}

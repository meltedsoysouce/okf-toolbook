//! Errors for the fallible constructors and pure transformations in `okf-core`.
//!
//! Parsing a bundle file never fails: problems found while reading are reported
//! as [`ParseIssue`](crate::parse::ParseIssue)s next to a best-effort result.
//! `CoreError` is only for inputs a caller hands us directly.

/// Error returned by constructors and authoring helpers.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CoreError {
    /// A string is not a normalized bundle-relative path.
    #[error("invalid bundle path {raw:?}: {reason}")]
    InvalidPath {
        /// The rejected input.
        raw: String,
        /// Why it was rejected.
        reason: &'static str,
    },
    /// A string is neither an RFC 3339 `date-time` with offset nor a `full-date` (SPEC §5).
    #[error("invalid OKF timestamp {raw:?}: expected RFC 3339 date-time with offset or YYYY-MM-DD")]
    InvalidTimestamp {
        /// The rejected input.
        raw: String,
    },
    /// A relative TTL such as `30d` could not be parsed or overflowed.
    #[error("invalid TTL {raw:?}: expected <positive integer><h|d|w>, e.g. 90d")]
    InvalidTtl {
        /// The rejected input.
        raw: String,
    },
    /// A request to render a new concept is incomplete or contradictory.
    #[error("invalid concept spec: {0}")]
    InvalidConceptSpec(String),
    /// A request to render an `index.md` is contradictory.
    #[error("invalid index request: {0}")]
    InvalidIndex(String),
    /// A set of byte replacements is out of bounds, overlapping, or splits a UTF-8 character.
    #[error("invalid byte edit: {0}")]
    InvalidEdit(String),
}

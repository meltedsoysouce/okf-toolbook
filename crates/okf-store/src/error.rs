//! Error types for filesystem, configuration, and security-boundary operations in `okf-store`.

use std::path::PathBuf;

use camino::Utf8PathBuf;
use okf_core::{BundleRelPath, CoreError};

/// Errors produced by [`crate::BundleReader`], [`crate::BundleWriter`], and path discovery.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// No bundle root (`.okf.toml` or `index.md` declaring `okf_version`) was found walking upward.
    #[error(
        "no OKF bundle found at or above `{start}` (expected `.okf.toml` or root `index.md` with `okf_version`)"
    )]
    BundleNotFound {
        /// Directory or file where upward discovery began.
        start: Utf8PathBuf,
    },

    /// Expected a bundle root directory, but the path is not a directory.
    #[error("bundle root `{path}` is not a directory")]
    NotADirectory {
        /// The offending path.
        path: Utf8PathBuf,
    },

    /// An OS filesystem path is not valid UTF-8.
    #[error("filesystem path `{}` is not valid UTF-8", path.display())]
    NonUtf8Path {
        /// Raw OS path.
        path: PathBuf,
    },

    /// Filesystem I/O failure with path context.
    #[error("I/O error at `{path}`: {source}")]
    Io {
        /// Path being accessed when the error occurred.
        path: Utf8PathBuf,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },

    /// Failed to parse `.okf.toml`.
    #[error("failed to parse config `{path}`: {source}")]
    ConfigParse {
        /// Path to `.okf.toml`.
        path: Utf8PathBuf,
        /// TOML parse error.
        #[source]
        source: toml::de::Error,
    },

    /// Failed to serialize `.okf.toml`.
    #[error("failed to serialize `.okf.toml`: {source}")]
    ConfigSerialize {
        /// TOML serialization error.
        #[source]
        source: toml::ser::Error,
    },

    /// An `ignore_globs` entry in `.okf.toml` is malformed.
    #[error("invalid ignore glob {pattern:?}: {reason}")]
    InvalidGlob {
        /// Raw glob pattern.
        pattern: String,
        /// Explanation of the syntax problem.
        reason: String,
    },

    /// An OS-relative input path cannot be converted into a bundle-relative path.
    #[error("invalid relative bundle path {raw:?}: {reason}")]
    InvalidOsRelPath {
        /// Raw caller input.
        raw: String,
        /// Why conversion failed.
        reason: &'static str,
    },

    /// Dot-prefixed paths are excluded from OKF bundles (SPEC §3.2 rule 4).
    #[error("dot-prefixed path `{path}` is outside the OKF bundle boundary (SPEC §3.2)")]
    HiddenPath {
        /// Rejected hidden path.
        path: BundleRelPath,
    },

    /// Reserved OKF files (`index.md`, `log.md`) cannot be created as concepts (SPEC §3.1).
    #[error("reserved filename `{path}` cannot be used as a concept (SPEC §3.1)")]
    ReservedPath {
        /// Rejected reserved path.
        path: BundleRelPath,
    },

    /// A concept target path has a non-Markdown extension.
    #[error("invalid concept path `{path}`: {reason}")]
    InvalidConceptPath {
        /// Rejected path.
        path: BundleRelPath,
        /// Explanation.
        reason: &'static str,
    },

    /// A symlink or path resolves outside the canonical bundle root (SPEC §3.2 rule 5, §6).
    #[error("symlink or path `{path}` escapes the bundle root")]
    SymlinkEscapesBundle {
        /// Path inside the bundle tree that escaped.
        path: Utf8PathBuf,
    },

    /// An in-bundle directory symlink forms a cycle.
    #[error("directory symlink loop detected at `{path}`")]
    SymlinkLoop {
        /// Path where the cycle was detected.
        path: Utf8PathBuf,
    },

    /// Target file already exists and `overwrite` was not enabled.
    #[error("file `{path}` already exists")]
    AlreadyExists {
        /// Existing bundle-relative path.
        path: BundleRelPath,
    },

    /// Another file in the bundle differs only by letter case (SPEC §6 cross-OS safety).
    #[error("case collision: requested `{requested}` collides with existing `{existing}`")]
    CaseCollision {
        /// Path already present in the bundle.
        existing: BundleRelPath,
        /// Path requested by the caller.
        requested: BundleRelPath,
    },

    /// A file changed on disk after it was loaded, so planned byte offsets no longer apply.
    #[error("`{path}` changed on disk since it was loaded; rerun the command")]
    ConcurrentModification {
        /// File whose current bytes differ from the loaded snapshot.
        path: BundleRelPath,
    },

    /// Pure domain validation error from `okf-core`.
    #[error(transparent)]
    Core(#[from] CoreError),
}

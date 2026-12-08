//! Filesystem and OS boundary for OKF v0.3 bundles:
//! - [`config`]: `.okf.toml` vault configuration and deterministic POSIX glob matching.
//! - [`path_io`]: upward bundle discovery, Windows/POSIX path normalization, and containment checks.
//! - [`reader`]: read-only [`BundleReader`] for full snapshots and fast frontmatter scans.
//! - [`writer`]: Sync-safe atomic [`BundleWriter`] for `init`, `new`, and lossless `lint --fix`.

pub mod config;
pub mod error;
pub mod path_io;
pub mod reader;
pub mod writer;

pub use config::{CONFIG_FILE_NAME, IgnoreGlobSet, VaultConfig};
pub use error::StoreError;
pub use path_io::{
    discover_bundle_root, normalize_concept_rel_input, normalize_concept_target,
    normalize_os_rel_input,
};
pub use reader::{BundleReader, FrontmatterRecord, LoadedBundle};
pub use writer::{
    BundleWriter, CreateConceptRequest, CreatedConcept, DEFAULT_FALLBACK_ACTOR, InitBundleOutcome,
    InitBundleRequest,
};

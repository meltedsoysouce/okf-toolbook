//! Lifecycle-aware, read-only search (`ls`, `grep`, `read`) over OKF bundles.
//!
//! - [`list_concepts`]: progressive disclosure from frontmatter only (`okf ls`).
//! - [`grep_bundle`]: regex search behind the visibility gate, with a skipped-match
//!   summary so gated concepts are never a silent blind spot (`okf grep`).
//! - [`render_grep_compact`]: the token-efficient agent text format for a [`GrepReport`].
//! - [`read_concept`]: one concept or section, with lifecycle warnings, `superseded_by`
//!   following, and the `--require-fresh` gate (`okf read`).

mod error;
mod grep;
mod ls;
mod read;
mod render;
mod summary;

pub use error::SearchError;
pub use grep::{
    FileMatch, GrepLine, GrepLineKind, GrepReport, GrepRequest, SkippedConceptMatch, grep_bundle,
};
pub use ls::{ConceptSummary, ListReport, ListRequest, SkippedCounts, list_concepts};
pub use read::{ReadReport, ReadRequest, read_concept};
pub use render::render_grep_compact;
pub use summary::SkipReason;

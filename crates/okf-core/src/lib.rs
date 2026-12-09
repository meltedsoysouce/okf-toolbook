//! Pure OKF v0.3 domain layer. No filesystem, environment, OS path, or clock access.
//!
//! - [`path`]: bundle-relative paths, concept IDs, and link resolution (SPEC §6).
//! - [`model`]: timestamps, actors, trust tiers, lifecycle, freshness, frontmatter families.
//! - [`parse`] / [`markdown`] / [`yaml`]: best-effort parsing of one file into a [`ParsedFile`].
//! - [`bundle`]: an in-memory [`BundleSnapshot`] with existence, attestability, and wikilink queries.
//! - [`visibility`]: the lifecycle/freshness gate used by search.
//! - [`author`]: text rendering for `okf new`, `index.md`, `log.md`, and lossless fixes.

pub mod author;
pub mod bundle;
pub mod error;
pub mod issue;
pub mod markdown;
pub mod model;
pub mod parse;
pub mod path;
pub mod visibility;
pub mod yaml;

pub use bundle::{
    Attestability, AttestabilityGap, BundleSnapshot, ComputationSource, WikilinkResolution,
};
pub use error::CoreError;
pub use issue::{ParseIssue, ParseIssueKind};
pub use markdown::{MarkdownAnalysis, WikilinkSpan};
pub use model::{
    Actor, ActorScheme, ConceptFrontmatter, Freshness, LifecycleStatus, Now, OkfTimestamp,
    RootIndexMeta, TimestampField, TrustTier,
};
pub use parse::{
    BundleEntry, ConceptDoc, ParsedFile, parse_file, parse_frontmatter_only, split_frontmatter,
};
pub use path::{BundleRelPath, CaseCollision, ConceptId, ResolvedRef, case_collisions};
pub use visibility::{StaleMode, VisibilityPolicy, VisibilityVerdict, evaluate_visibility};

//! OKF v0.3 domain model: time, actors, trust, lifecycle, and frontmatter families.

mod actor;
mod frontmatter;
mod lifecycle;
mod timestamp;
mod trust;

pub use actor::{Actor, ActorScheme};
pub use frontmatter::{
    ATTESTED_COMPUTATION_TYPE, AttesterSpec, ConceptFrontmatter, ExecutorSpec, GeneratedMeta,
    ParameterSpec, RootIndexMeta, SourceEntry, UsageWindow, VerifiedEvent,
};
pub use lifecycle::{Freshness, LifecycleStatus};
pub use timestamp::{Now, OkfTimestamp, TimestampField};
pub use trust::{TrustTier, current_events};

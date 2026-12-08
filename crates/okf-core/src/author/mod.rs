//! Pure authoring helpers: new concepts, `index.md`, `log.md`, TTLs, and lossless edits.
//!
//! Every function returns text; writing it to disk is `okf-store`'s job.

mod concept;
mod edit;
mod index;
mod log;
mod ttl;
mod yaml_out;

pub use concept::{NewConceptSpec, render_new_concept};
pub use edit::apply_byte_replacements;
pub use index::{IndexEntry, render_or_update_index};
pub use log::prepend_log_entry;
pub use ttl::TtlDuration;
pub use yaml_out::{double_quoted, yaml_string};

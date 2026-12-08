//! Pure, deterministic lint engine over in-memory bundle snapshots.
//!
//! [`check_bundle`] reads only a [`BundleSnapshot`](okf_core::BundleSnapshot) and an
//! injected [`Now`](okf_core::Now): no file system, environment, or clock access.
//! Diagnostics come back sorted by `(path, line, code)`, so the same snapshot and the
//! same `now` always produce the same report.

mod diagnostic;
mod rules;

pub use diagnostic::{
    Diagnostic, FixEdit, LintOptions, LintReport, LintSummary, RuleCode, Severity,
};
pub use rules::check_bundle;

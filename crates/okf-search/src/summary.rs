//! Shared helpers for concept metadata and in-bundle path resolution.

use okf_core::{BundleRelPath, ConceptDoc, Freshness, ResolvedRef, VisibilityVerdict};
use okf_store::{BundleReader, FrontmatterRecord, StoreError};
use serde::Serialize;

use crate::error::SearchError;

/// `title`, or the file stem when the frontmatter has none (SPEC §4.1).
pub(crate) fn effective_title(path: &BundleRelPath, doc: &ConceptDoc) -> String {
    doc.frontmatter
        .title
        .clone()
        .unwrap_or_else(|| file_stem(path).to_owned())
}

/// The file name without `.md`.
pub(crate) fn file_stem(path: &BundleRelPath) -> &str {
    let name = path.file_name();
    name.strip_suffix(".md").unwrap_or(name)
}

/// Resolve a `superseded_by` value written in the file at `from` to an in-bundle path.
pub(crate) fn resolve_superseded(from: &BundleRelPath, raw: &str) -> Option<BundleRelPath> {
    ResolvedRef::resolve(from, raw).in_bundle_target().cloned()
}

/// Frontmatter records of concepts not matched by `ignore_globs`, in path order.
pub(crate) fn concept_records(
    reader: &BundleReader,
) -> Result<Vec<FrontmatterRecord>, SearchError> {
    let mut records = reader.scan_frontmatters()?;
    records.retain(|record| record.parsed.concept().is_some() && !reader.is_ignored(&record.path));
    Ok(records)
}

/// Read `path`, or `<path>.md` when `path` has no extension, returning the path that exists.
/// `Ok(None)` means neither file exists.
pub(crate) fn read_with_md_fallback(
    reader: &BundleReader,
    path: &BundleRelPath,
) -> Result<Option<(BundleRelPath, String)>, SearchError> {
    let mut candidates = vec![path.clone()];
    if path.extension().is_none()
        && let Ok(with_md) = BundleRelPath::new(&format!("{}.md", path.as_str()))
    {
        candidates.push(with_md);
    }
    for candidate in candidates {
        match reader.read_text(&candidate) {
            Ok(text) => return Ok(Some((candidate, text))),
            Err(StoreError::Io { source, .. })
                if matches!(
                    source.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::IsADirectory
                ) => {}
            Err(other) => return Err(other.into()),
        }
    }
    Ok(None)
}

/// Why a concept that matched the query was held back by a lifecycle gate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum SkipReason {
    /// Stale or malformed `stale_after`.
    Stale {
        /// The freshness evaluation.
        freshness: Freshness,
    },
    /// `status: deprecated`.
    Deprecated,
    /// `status: draft`.
    Draft,
    /// An unknown `status`.
    CustomStatus {
        /// The raw status.
        status: String,
    },
}

impl SkipReason {
    /// The gate behind an `Excluded*` verdict; `None` for included or query-filtered concepts.
    pub(crate) fn from_verdict(verdict: VisibilityVerdict) -> Option<Self> {
        match verdict {
            VisibilityVerdict::ExcludedStale { freshness } => Some(Self::Stale { freshness }),
            VisibilityVerdict::ExcludedDeprecated { .. } => Some(Self::Deprecated),
            VisibilityVerdict::ExcludedDraft => Some(Self::Draft),
            VisibilityVerdict::ExcludedCustomStatus { status } => {
                Some(Self::CustomStatus { status })
            }
            VisibilityVerdict::Include { .. } | VisibilityVerdict::FilteredByQuery { .. } => None,
        }
    }
}

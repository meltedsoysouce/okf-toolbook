//! `okf ls`: progressive disclosure from frontmatter only (OKF v0.3 §8).

use okf_core::{
    BundleRelPath, ConceptId, Freshness, LifecycleStatus, Now, TrustTier, VisibilityPolicy,
    VisibilityVerdict, evaluate_visibility,
};
use okf_store::{BundleReader, normalize_os_rel_input};
use serde::Serialize;

use crate::error::SearchError;
use crate::summary::{SkipReason, concept_records, effective_title};

/// Parameters for [`list_concepts`].
#[derive(Debug, Clone, Default)]
pub struct ListRequest {
    /// Directory to list, as typed (`/` or `\`). `None`, `""`, or `.` lists the whole bundle.
    pub folder: Option<String>,
    /// Query filters and lifecycle gates.
    pub policy: VisibilityPolicy,
}

/// One concept as shown by `okf ls`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConceptSummary {
    /// Bundle-relative path.
    pub path: BundleRelPath,
    /// Concept ID (path without `.md`).
    pub id: ConceptId,
    /// `type`.
    #[serde(rename = "type")]
    pub type_name: String,
    /// `title` as written.
    pub title: Option<String>,
    /// `title`, or the file stem when absent.
    pub effective_title: String,
    /// `description`.
    pub description: Option<String>,
    /// `tags`.
    pub tags: Vec<String>,
    /// Lifecycle status.
    pub status: LifecycleStatus,
    /// Trust tier from current verification events.
    pub trust_tier: TrustTier,
    /// Freshness at `now`.
    pub freshness: Freshness,
    /// Included only because `--stale=warn`.
    pub stale_warning: bool,
    /// `superseded_by` as written.
    pub superseded_by: Option<String>,
}

/// How many concepts matched the query but were held back by a lifecycle gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct SkippedCounts {
    /// Stale or malformed `stale_after`.
    pub stale: usize,
    /// `status: deprecated`.
    pub deprecated: usize,
    /// `status: draft`.
    pub draft: usize,
    /// Unknown `status` values.
    pub custom_status: usize,
}

impl SkippedCounts {
    /// Count one gated concept.
    pub(crate) fn record(&mut self, reason: &SkipReason) {
        match reason {
            SkipReason::Stale { .. } => self.stale += 1,
            SkipReason::Deprecated => self.deprecated += 1,
            SkipReason::Draft => self.draft += 1,
            SkipReason::CustomStatus { .. } => self.custom_status += 1,
        }
    }

    /// Total skipped concepts.
    #[must_use]
    pub fn total(&self) -> usize {
        self.stale + self.deprecated + self.draft + self.custom_status
    }
}

/// The result of [`list_concepts`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct ListReport {
    /// Visible concepts in path order.
    pub items: Vec<ConceptSummary>,
    /// Concepts that matched the query but were gated.
    pub skipped: SkippedCounts,
}

/// List visible concepts under `req.folder` without reading Markdown bodies.
///
/// # Errors
/// Returns [`SearchError::Store`] when the folder is not a valid bundle-relative path or the
/// bundle cannot be scanned.
pub fn list_concepts(
    reader: &BundleReader,
    now: Now,
    req: &ListRequest,
) -> Result<ListReport, SearchError> {
    let folder = normalize_folder(req.folder.as_deref())?;
    let mut report = ListReport::default();

    for record in concept_records(reader)? {
        let Some(doc) = record.parsed.concept() else {
            continue;
        };
        if let Some(dir) = &folder
            && !record.path.is_inside_dir(dir.as_str())
        {
            continue;
        }
        let verdict = evaluate_visibility(doc, now, &req.policy);
        let VisibilityVerdict::Include { stale_warning } = verdict else {
            if let Some(reason) = SkipReason::from_verdict(verdict) {
                report.skipped.record(&reason);
            }
            continue;
        };
        let fm = &doc.frontmatter;
        report.items.push(ConceptSummary {
            effective_title: effective_title(&record.path, doc),
            path: record.path.clone(),
            id: doc.id.clone(),
            type_name: fm.type_name.clone(),
            title: fm.title.clone(),
            description: fm.description.clone(),
            tags: fm.tags.clone(),
            status: fm.status.clone(),
            trust_tier: fm.trust_tier(),
            freshness: fm.freshness(now),
            stale_warning,
            superseded_by: fm.superseded_by.clone(),
        });
    }
    Ok(report)
}

/// Normalize a user-typed directory; `None` means the bundle root.
fn normalize_folder(raw: Option<&str>) -> Result<Option<BundleRelPath>, SearchError> {
    let Some(raw) = raw else { return Ok(None) };
    let trimmed = raw.trim().trim_end_matches(['/', '\\']);
    if trimmed.is_empty() || trimmed == "." {
        return Ok(None);
    }
    Ok(Some(normalize_os_rel_input(trimmed)?))
}

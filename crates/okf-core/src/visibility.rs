//! The lifecycle / freshness gate for search (SPEC §5.4, §5.5, §11.2).
//!
//! Query filters (`--type`, `--tag`, `--min-trust`) are checked first. A concept that
//! fails them is [`VisibilityVerdict::FilteredByQuery`] and is not reported anywhere.
//! A concept that matches the query but is gated by lifecycle or freshness gets an
//! `Excluded*` verdict, so `okf grep` can report it as `skipped` instead of hiding it.

use serde::Serialize;

use crate::model::{Freshness, LifecycleStatus, Now, TrustTier};
use crate::parse::ConceptDoc;

/// How to treat stale (or malformed `stale_after`) concepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StaleMode {
    /// Exclude and report as skipped.
    #[default]
    Exclude,
    /// Include with a warning.
    Warn,
    /// Include without a warning.
    Include,
}

/// Search visibility settings. The default shows only current, fresh, stable concepts.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VisibilityPolicy {
    /// Treatment of stale concepts.
    pub stale: StaleMode,
    /// Include `status: deprecated`.
    pub include_deprecated: bool,
    /// Include `status: draft`.
    pub include_draft: bool,
    /// Include unknown status values.
    pub include_custom_status: bool,
    /// Any-of filter on `type` (ASCII case-insensitive). Empty = no filter.
    pub types: Vec<String>,
    /// All-of filter on `tags` (case-insensitive). Empty = no filter.
    pub tags: Vec<String>,
    /// Minimum trust tier.
    pub min_trust: Option<TrustTier>,
}

/// Which query filter a concept failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryMismatch {
    /// `type` not in the requested types.
    Type,
    /// A requested tag is missing.
    Tag,
    /// Trust tier below the minimum.
    Trust,
}

/// The gate's decision for one concept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum VisibilityVerdict {
    /// Search it.
    Include {
        /// Stale, but [`StaleMode::Warn`] lets it through.
        stale_warning: bool,
    },
    /// Does not match the user's query filters; not reported.
    FilteredByQuery {
        /// The failed filter.
        mismatch: QueryMismatch,
    },
    /// Matches the query but is stale or has a malformed `stale_after`.
    ExcludedStale {
        /// The freshness evaluation.
        freshness: Freshness,
    },
    /// Matches the query but is deprecated.
    ExcludedDeprecated {
        /// Replacement path as written, to redirect the reader.
        superseded_by: Option<String>,
    },
    /// Matches the query but is a draft.
    ExcludedDraft,
    /// Matches the query but has an unknown status (shown raw, SPEC §5.4).
    ExcludedCustomStatus {
        /// The raw status.
        status: String,
    },
}

impl VisibilityVerdict {
    /// Whether the concept's body should be searched.
    #[must_use]
    pub fn is_included(&self) -> bool {
        matches!(self, Self::Include { .. })
    }

    /// Whether the concept matched the query but a lifecycle/freshness gate held it back.
    #[must_use]
    pub fn is_skipped(&self) -> bool {
        !matches!(self, Self::Include { .. } | Self::FilteredByQuery { .. })
    }
}

/// Decide whether `concept` is visible at `now` under `policy`.
#[must_use]
pub fn evaluate_visibility(
    concept: &ConceptDoc,
    now: Now,
    policy: &VisibilityPolicy,
) -> VisibilityVerdict {
    let fm = &concept.frontmatter;

    if !policy.types.is_empty()
        && !policy
            .types
            .iter()
            .any(|t| t.eq_ignore_ascii_case(&fm.type_name))
    {
        return VisibilityVerdict::FilteredByQuery {
            mismatch: QueryMismatch::Type,
        };
    }
    let has_tag = |wanted: &String| {
        let wanted = wanted.to_lowercase();
        fm.tags.iter().any(|tag| tag.to_lowercase() == wanted)
    };
    if !policy.tags.iter().all(has_tag) {
        return VisibilityVerdict::FilteredByQuery {
            mismatch: QueryMismatch::Tag,
        };
    }
    if let Some(min) = policy.min_trust
        && fm.trust_tier() < min
    {
        return VisibilityVerdict::FilteredByQuery {
            mismatch: QueryMismatch::Trust,
        };
    }

    match &fm.status {
        LifecycleStatus::Deprecated if !policy.include_deprecated => {
            return VisibilityVerdict::ExcludedDeprecated {
                superseded_by: fm.superseded_by.clone(),
            };
        }
        LifecycleStatus::Draft if !policy.include_draft => return VisibilityVerdict::ExcludedDraft,
        LifecycleStatus::Custom(status) if !policy.include_custom_status => {
            return VisibilityVerdict::ExcludedCustomStatus {
                status: status.clone(),
            };
        }
        LifecycleStatus::Stable
        | LifecycleStatus::Deprecated
        | LifecycleStatus::Draft
        | LifecycleStatus::Custom(_) => {}
    }

    let freshness = fm.freshness(now);
    if !freshness.needs_review() {
        return VisibilityVerdict::Include {
            stale_warning: false,
        };
    }
    match policy.stale {
        StaleMode::Exclude => VisibilityVerdict::ExcludedStale { freshness },
        StaleMode::Warn => VisibilityVerdict::Include {
            stale_warning: true,
        },
        StaleMode::Include => VisibilityVerdict::Include {
            stale_warning: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse_file;
    use crate::path::BundleRelPath;

    fn concept(frontmatter: &str) -> ConceptDoc {
        let raw = format!("---\n{frontmatter}---\n");
        parse_file(&BundleRelPath::new("c.md").unwrap(), &raw)
            .concept()
            .cloned()
            .unwrap()
    }

    fn now() -> Now {
        Now::parse_rfc3339("2026-06-27T00:00:00Z").unwrap()
    }

    #[test]
    fn default_policy_gates_lifecycle_and_freshness() {
        let policy = VisibilityPolicy::default();
        assert_eq!(
            evaluate_visibility(&concept("type: M\n"), now(), &policy),
            VisibilityVerdict::Include {
                stale_warning: false
            }
        );
        assert_eq!(
            evaluate_visibility(
                &concept("type: M\nstatus: deprecated\nsuperseded_by: /n.md\n"),
                now(),
                &policy
            ),
            VisibilityVerdict::ExcludedDeprecated {
                superseded_by: Some("/n.md".into())
            }
        );
        assert_eq!(
            evaluate_visibility(&concept("type: M\nstatus: draft\n"), now(), &policy),
            VisibilityVerdict::ExcludedDraft
        );
        assert_eq!(
            evaluate_visibility(&concept("type: M\nstatus: archived\n"), now(), &policy),
            VisibilityVerdict::ExcludedCustomStatus {
                status: "archived".into()
            }
        );
        let stale = evaluate_visibility(
            &concept("type: M\nstale_after: \"2026-06-15\"\n"),
            now(),
            &policy,
        );
        assert!(matches!(stale, VisibilityVerdict::ExcludedStale { .. }) && stale.is_skipped());
        let malformed =
            evaluate_visibility(&concept("type: M\nstale_after: soon\n"), now(), &policy);
        assert_eq!(
            malformed,
            VisibilityVerdict::ExcludedStale {
                freshness: Freshness::Malformed { raw: "soon".into() }
            }
        );
    }

    #[test]
    fn stale_modes() {
        let doc = concept("type: M\nstale_after: \"2026-06-15\"\n");
        let warn = VisibilityPolicy {
            stale: StaleMode::Warn,
            ..VisibilityPolicy::default()
        };
        assert_eq!(
            evaluate_visibility(&doc, now(), &warn),
            VisibilityVerdict::Include {
                stale_warning: true
            }
        );
        let include = VisibilityPolicy {
            stale: StaleMode::Include,
            ..VisibilityPolicy::default()
        };
        assert!(evaluate_visibility(&doc, now(), &include).is_included());
    }

    #[test]
    fn query_filters_come_before_gates() {
        let doc = concept("type: Metric\ntags: [Finance]\nstatus: deprecated\n");
        let wrong_type = VisibilityPolicy {
            types: vec!["Playbook".into()],
            ..VisibilityPolicy::default()
        };
        let verdict = evaluate_visibility(&doc, now(), &wrong_type);
        assert_eq!(
            verdict,
            VisibilityVerdict::FilteredByQuery {
                mismatch: QueryMismatch::Type
            }
        );
        assert!(!verdict.is_skipped());

        let matching = VisibilityPolicy {
            types: vec!["metric".into()],
            tags: vec!["finance".into()],
            ..VisibilityPolicy::default()
        };
        // Matches the query, so the deprecation is reported as skipped.
        assert!(evaluate_visibility(&doc, now(), &matching).is_skipped());

        let missing_tag = VisibilityPolicy {
            tags: vec!["finance".into(), "ops".into()],
            ..VisibilityPolicy::default()
        };
        assert_eq!(
            evaluate_visibility(&doc, now(), &missing_tag),
            VisibilityVerdict::FilteredByQuery {
                mismatch: QueryMismatch::Tag
            }
        );
        let trust = VisibilityPolicy {
            min_trust: Some(TrustTier::MachineConfirmed),
            ..VisibilityPolicy::default()
        };
        assert_eq!(
            evaluate_visibility(&doc, now(), &trust),
            VisibilityVerdict::FilteredByQuery {
                mismatch: QueryMismatch::Trust
            }
        );
    }
}

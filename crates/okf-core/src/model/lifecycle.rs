//! Lifecycle status (SPEC §5.4) and freshness (SPEC §5.5).

use std::fmt;

use serde::{Serialize, Serializer};

use super::timestamp::{Now, OkfTimestamp, TimestampField};

/// The `status` of a concept.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum LifecycleStatus {
    /// `draft`: not yet reviewed.
    Draft,
    /// `stable`, or `status` absent/empty: ready for consumption.
    #[default]
    Stable,
    /// `deprecated`: kept for links and history.
    Deprecated,
    /// Any other value. Not stable; filters to current knowledge exclude it.
    Custom(String),
}

impl LifecycleStatus {
    /// Classify a `status` value. `None` or blank means `stable`. Matching is exact.
    #[must_use]
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.map(str::trim) {
            None | Some("" | "stable") => Self::Stable,
            Some("draft") => Self::Draft,
            Some("deprecated") => Self::Deprecated,
            Some(other) => Self::Custom(other.to_owned()),
        }
    }

    /// `true` only for [`LifecycleStatus::Stable`].
    #[must_use]
    pub fn is_current_stable(&self) -> bool {
        matches!(self, Self::Stable)
    }

    /// The raw status text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Draft => "draft",
            Self::Stable => "stable",
            Self::Deprecated => "deprecated",
            Self::Custom(raw) => raw,
        }
    }
}

impl fmt::Display for LifecycleStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for LifecycleStatus {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// The result of comparing `stale_after` with the current time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Freshness {
    /// No `stale_after` (absent, null, or empty).
    NoDeadline,
    /// `now < stale_after`.
    Fresh {
        /// The deadline.
        until: OkfTimestamp,
    },
    /// `now >= stale_after`.
    Stale {
        /// The deadline that passed.
        since: OkfTimestamp,
    },
    /// A value that does not parse; never fresh (SPEC §5.5).
    Malformed {
        /// The value as written.
        raw: String,
    },
}

impl Freshness {
    /// Evaluate a `stale_after` field at `now`.
    #[must_use]
    pub fn evaluate(stale_after: Option<&TimestampField>, now: Now) -> Self {
        match stale_after {
            None => Self::NoDeadline,
            Some(TimestampField::Malformed { raw }) => Self::Malformed { raw: raw.clone() },
            Some(TimestampField::Valid { value }) => {
                if now.0 >= value.as_utc_instant() {
                    Self::Stale { since: *value }
                } else {
                    Self::Fresh { until: *value }
                }
            }
        }
    }

    /// Whether the concept must be treated as not fresh: stale or malformed.
    #[must_use]
    pub fn needs_review(&self) -> bool {
        matches!(self, Self::Stale { .. } | Self::Malformed { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now(raw: &str) -> Now {
        Now::parse_rfc3339(raw).unwrap()
    }

    #[test]
    fn status_vocabulary() {
        assert_eq!(LifecycleStatus::parse(None), LifecycleStatus::Stable);
        assert_eq!(LifecycleStatus::parse(Some("  ")), LifecycleStatus::Stable);
        assert_eq!(
            LifecycleStatus::parse(Some("draft")),
            LifecycleStatus::Draft
        );
        assert_eq!(
            LifecycleStatus::parse(Some("Stable")),
            LifecycleStatus::Custom("Stable".into())
        );
        assert!(!LifecycleStatus::parse(Some("archived")).is_current_stable());
    }

    #[test]
    fn freshness_boundaries() {
        let deadline = TimestampField::parse("2026-06-15T00:00:00Z");
        assert!(matches!(
            Freshness::evaluate(Some(&deadline), now("2026-06-14T23:59:59Z")),
            Freshness::Fresh { .. }
        ));
        // now == stale_after is stale.
        assert!(matches!(
            Freshness::evaluate(Some(&deadline), now("2026-06-15T00:00:00Z")),
            Freshness::Stale { .. }
        ));
        let malformed = TimestampField::parse("soon");
        let verdict = Freshness::evaluate(Some(&malformed), now("2020-01-01T00:00:00Z"));
        assert_eq!(verdict, Freshness::Malformed { raw: "soon".into() });
        assert!(verdict.needs_review());
        assert_eq!(
            Freshness::evaluate(None, now("2020-01-01T00:00:00Z")),
            Freshness::NoDeadline
        );
    }
}

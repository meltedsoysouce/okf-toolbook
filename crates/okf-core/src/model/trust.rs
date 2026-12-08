//! Trust tiers from current verification events (SPEC §5.3).

use std::fmt;

use serde::{Serialize, Serializer};

use super::frontmatter::{GeneratedMeta, VerifiedEvent};
use super::timestamp::TimestampField;

/// Trust tier, ordered from lowest to highest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TrustTier {
    /// No current verification event.
    Unverified,
    /// Current events from non-`human:` actors only.
    MachineConfirmed,
    /// At least one current event from a `human:` actor.
    HumanReviewed,
}

impl TrustTier {
    /// Compute the tier from current events only.
    ///
    /// An event is current when `at >= generated.at`, or when `generated` or
    /// `generated.at` is absent. When `generated.at` is present but malformed,
    /// currency cannot be decided and no event counts (the safe direction, SPEC §13.1).
    #[must_use]
    pub fn compute(generated: Option<&GeneratedMeta>, verified: &[VerifiedEvent]) -> Self {
        current_events(generated, verified).fold(Self::Unverified, |tier, event| {
            let event_tier = if event.by.is_human() {
                Self::HumanReviewed
            } else {
                Self::MachineConfirmed
            };
            tier.max(event_tier)
        })
    }

    /// The kebab-case name (`human-reviewed`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unverified => "unverified",
            Self::MachineConfirmed => "machine-confirmed",
            Self::HumanReviewed => "human-reviewed",
        }
    }

    /// Parse a tier name; accepts `-` or `_` separators, case-insensitively.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().replace('_', "-").as_str() {
            "unverified" => Some(Self::Unverified),
            "machine-confirmed" => Some(Self::MachineConfirmed),
            "human-reviewed" => Some(Self::HumanReviewed),
            _ => None,
        }
    }
}

/// The verification events that count for the trust tier (SPEC §5.3).
pub fn current_events<'a>(
    generated: Option<&'a GeneratedMeta>,
    verified: &'a [VerifiedEvent],
) -> impl Iterator<Item = &'a VerifiedEvent> {
    // `None` threshold: every event counts. `Some(None)`: no event can count.
    let threshold = match generated.and_then(|g| g.at.as_ref()) {
        None => None,
        Some(TimestampField::Valid { value }) => Some(Some(value.as_utc_instant())),
        Some(TimestampField::Malformed { .. }) => Some(None),
    };
    verified.iter().filter(move |event| match threshold {
        None => true,
        Some(Some(generated_at)) => event.at.as_utc_instant() >= generated_at,
        Some(None) => false,
    })
}

impl fmt::Display for TrustTier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for TrustTier {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Actor, OkfTimestamp};

    fn event(by: &str, at: &str) -> VerifiedEvent {
        VerifiedEvent {
            by: Actor::parse(by),
            at: OkfTimestamp::parse(at).unwrap(),
            line: 1,
        }
    }

    fn generated(at: Option<&str>) -> GeneratedMeta {
        GeneratedMeta {
            by: Some(Actor::parse("agent/v1")),
            at: at.map(TimestampField::parse),
            line: 1,
        }
    }

    #[test]
    fn tiers_from_current_events() {
        let g = generated(Some("2026-06-20T14:00:00Z"));
        assert_eq!(TrustTier::compute(Some(&g), &[]), TrustTier::Unverified);
        assert_eq!(
            TrustTier::compute(Some(&g), &[event("team:fpa", "2026-06-21T00:00:00Z")]),
            TrustTier::MachineConfirmed
        );
        assert_eq!(
            TrustTier::compute(
                Some(&g),
                &[
                    event("process:x", "2026-06-21T00:00:00Z"),
                    event("human:a", "2026-06-20T14:00:00Z"),
                ]
            ),
            TrustTier::HumanReviewed
        );
    }

    #[test]
    fn regeneration_after_review_downgrades() {
        let g = generated(Some("2026-06-26T00:00:00Z"));
        let events = [
            event("human:a", "2026-06-25T09:00:00Z"),
            event("process:nightly", "2026-06-26T02:00:00Z"),
        ];
        assert_eq!(
            TrustTier::compute(Some(&g), &events),
            TrustTier::MachineConfirmed
        );
        // Without generated (or generated.at), every event is current.
        assert_eq!(TrustTier::compute(None, &events), TrustTier::HumanReviewed);
        assert_eq!(
            TrustTier::compute(Some(&generated(None)), &events),
            TrustTier::HumanReviewed
        );
        // Malformed generated.at: no event can be shown to be current.
        assert_eq!(
            TrustTier::compute(Some(&generated(Some("yesterday"))), &events),
            TrustTier::Unverified
        );
    }

    #[test]
    fn date_only_generated_compares_at_utc_midnight() {
        let g = generated(Some("2026-06-20"));
        assert_eq!(
            TrustTier::compute(Some(&g), &[event("human:a", "2026-06-20T00:00:00Z")]),
            TrustTier::HumanReviewed
        );
        assert_eq!(
            TrustTier::compute(Some(&g), &[event("human:a", "2026-06-19T23:59:59Z")]),
            TrustTier::Unverified
        );
    }

    #[test]
    fn ordering_and_names() {
        assert!(TrustTier::Unverified < TrustTier::MachineConfirmed);
        assert!(TrustTier::MachineConfirmed < TrustTier::HumanReviewed);
        assert_eq!(
            TrustTier::parse("Human_Reviewed"),
            Some(TrustTier::HumanReviewed)
        );
    }
}

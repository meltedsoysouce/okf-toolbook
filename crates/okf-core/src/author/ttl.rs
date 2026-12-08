//! Relative TTLs converted to an absolute `stale_after` (SPEC §5.5 requires an absolute instant).

use time::Duration;

use crate::error::CoreError;
use crate::model::{Now, OkfTimestamp};

/// A positive relative duration such as `24h`, `30d`, or `12w`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TtlDuration(Duration);

impl TtlDuration {
    /// Parse `<positive integer><unit>` with unit `h` (hours), `d` (days), or `w` (weeks).
    ///
    /// # Errors
    /// Returns [`CoreError::InvalidTtl`] for any other form, zero, or overflow.
    pub fn parse(raw: &str) -> Result<Self, CoreError> {
        let invalid = || CoreError::InvalidTtl {
            raw: raw.to_owned(),
        };
        let value = raw.trim();
        let unit = value.chars().last().ok_or_else(invalid)?;
        let digits = &value[..value.len() - unit.len_utf8()];
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid());
        }
        let n: i64 = digits.parse().map_err(|_| invalid())?;
        if n == 0 {
            return Err(invalid());
        }
        let hours_per_unit = match unit {
            'h' => 1,
            'd' => 24,
            'w' => 24 * 7,
            _ => return Err(invalid()),
        };
        n.checked_mul(hours_per_unit)
            .and_then(|hours| hours.checked_mul(3600))
            .map(|seconds| Self(Duration::seconds(seconds)))
            .ok_or_else(invalid)
    }

    /// The duration.
    #[must_use]
    pub fn as_duration(self) -> Duration {
        self.0
    }

    /// `now + ttl` as an absolute UTC date-time, truncated to whole seconds.
    ///
    /// # Errors
    /// Returns [`CoreError::InvalidTtl`] when the result is out of range.
    pub fn stale_after_from(self, now: Now) -> Result<OkfTimestamp, CoreError> {
        now.0
            .checked_add(self.0)
            .and_then(|instant| instant.replace_nanosecond(0).ok())
            .map(OkfTimestamp::DateTime)
            .ok_or_else(|| CoreError::InvalidTtl {
                raw: format!("{} seconds", self.0.whole_seconds()),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_units_and_adds_to_now() {
        let now = Now::parse_rfc3339("2026-12-09T07:48:12.5+09:00").unwrap();
        let at = TtlDuration::parse("90d")
            .unwrap()
            .stale_after_from(now)
            .unwrap();
        assert_eq!(at.to_rfc3339(), "2027-03-08T22:48:12Z");
        assert_eq!(
            TtlDuration::parse("24h").unwrap(),
            TtlDuration::parse("1d").unwrap()
        );
        assert_eq!(
            TtlDuration::parse("2w").unwrap(),
            TtlDuration::parse("14d").unwrap()
        );
    }

    #[test]
    fn rejects_bad_ttls() {
        for bad in [
            "",
            "d",
            "0d",
            "-1d",
            "1.5d",
            "10",
            "3m",
            "1y",
            "99999999999999999999d",
        ] {
            assert!(TtlDuration::parse(bad).is_err(), "{bad:?}");
        }
    }
}

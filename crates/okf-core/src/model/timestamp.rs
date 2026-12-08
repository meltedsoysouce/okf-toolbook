//! Injected current time and OKF timestamps (SPEC §5).

use std::fmt;

use serde::{Serialize, Serializer};
use time::format_description::well_known::Rfc3339;
use time::macros::format_description;
use time::{Date, OffsetDateTime, UtcOffset};

use crate::error::CoreError;

/// The current instant, injected by the caller. `okf-core` never reads the clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Now(pub OffsetDateTime);

impl Now {
    /// Parse an RFC 3339 date-time with offset; the result is normalized to UTC.
    ///
    /// # Errors
    /// Returns [`CoreError::InvalidTimestamp`] if `raw` is not an RFC 3339 date-time with offset.
    pub fn parse_rfc3339(raw: &str) -> Result<Self, CoreError> {
        OffsetDateTime::parse(raw.trim(), &Rfc3339)
            .map(Self::from_utc)
            .map_err(|_| CoreError::InvalidTimestamp {
                raw: raw.to_owned(),
            })
    }

    /// Wrap an instant, normalizing its offset to UTC.
    #[must_use]
    pub fn from_utc(instant: OffsetDateTime) -> Self {
        Self(instant.to_offset(UtcOffset::UTC))
    }

    /// The instant in UTC.
    #[must_use]
    pub fn instant(self) -> OffsetDateTime {
        self.0
    }

    /// The UTC calendar date (e.g. for `log.md` headings).
    #[must_use]
    pub fn date(self) -> Date {
        self.0.to_offset(UtcOffset::UTC).date()
    }
}

/// A valid OKF timestamp: RFC 3339 `date-time` with an offset, or `full-date` (SPEC §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OkfTimestamp {
    /// A date-time with an explicit `Z` or numeric offset.
    DateTime(OffsetDateTime),
    /// A date only, meaning the start of that day in UTC.
    DateOnlyUtc(Date),
}

impl OkfTimestamp {
    /// Parse a timestamp. A date-time without an offset is invalid (SPEC §13.2).
    ///
    /// # Errors
    /// Returns [`CoreError::InvalidTimestamp`] for any other form.
    pub fn parse(raw: &str) -> Result<Self, CoreError> {
        let value = raw.trim();
        let invalid = || CoreError::InvalidTimestamp {
            raw: raw.to_owned(),
        };
        if value.len() == 10 {
            return Date::parse(value, format_description!("[year]-[month]-[day]"))
                .map(Self::DateOnlyUtc)
                .map_err(|_| invalid());
        }
        OffsetDateTime::parse(value, &Rfc3339)
            .map(Self::DateTime)
            .map_err(|_| invalid())
    }

    /// The instant this timestamp denotes, in UTC.
    #[must_use]
    pub fn as_utc_instant(&self) -> OffsetDateTime {
        match self {
            Self::DateTime(instant) => instant.to_offset(UtcOffset::UTC),
            Self::DateOnlyUtc(date) => date.midnight().assume_utc(),
        }
    }

    /// Canonical RFC 3339 text: `YYYY-MM-DD` for a date, UTC `...Z` for a date-time.
    #[must_use]
    pub fn to_rfc3339(&self) -> String {
        self.to_string()
    }
}

impl fmt::Display for OkfTimestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DateOnlyUtc(date) => write!(
                f,
                "{:04}-{:02}-{:02}",
                date.year(),
                u8::from(date.month()),
                date.day()
            ),
            Self::DateTime(_) => {
                let text = self
                    .as_utc_instant()
                    .format(&Rfc3339)
                    .map_err(|_| fmt::Error)?;
                f.write_str(&text)
            }
        }
    }
}

impl Serialize for OkfTimestamp {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

/// A timestamp key that is present: either valid or malformed with its raw text kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum TimestampField {
    /// A valid timestamp.
    Valid {
        /// The parsed value.
        value: OkfTimestamp,
    },
    /// A non-empty value that does not parse (SPEC §5.5: never treated as fresh).
    Malformed {
        /// The value as written.
        raw: String,
    },
}

impl TimestampField {
    /// Classify a present, non-empty value.
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match OkfTimestamp::parse(raw) {
            Ok(value) => Self::Valid { value },
            Err(_) => Self::Malformed {
                raw: raw.to_owned(),
            },
        }
    }

    /// The valid timestamp, if any.
    #[must_use]
    pub fn valid(&self) -> Option<&OkfTimestamp> {
        match self {
            Self::Valid { value } => Some(value),
            Self::Malformed { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    #[test]
    fn parses_both_forms() {
        let dt = OkfTimestamp::parse("2026-06-30T14:00:00+02:00").unwrap();
        assert_eq!(dt.as_utc_instant(), datetime!(2026-06-30 12:00:00 UTC));
        assert_eq!(dt.to_rfc3339(), "2026-06-30T12:00:00Z");
        let date = OkfTimestamp::parse("2026-06-30").unwrap();
        assert_eq!(date.as_utc_instant(), datetime!(2026-06-30 00:00:00 UTC));
        assert_eq!(date.to_rfc3339(), "2026-06-30");
    }

    #[test]
    fn rejects_offsetless_and_other_forms() {
        for bad in [
            "2026-06-30T14:00:00",
            "2026-06-30 14:00",
            "2026/06/30",
            "next tuesday",
            "2026-13-01",
            "",
        ] {
            assert!(OkfTimestamp::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn now_normalizes_to_utc() {
        let now = Now::parse_rfc3339("2026-06-27T09:00:00+09:00").unwrap();
        assert_eq!(now.0, datetime!(2026-06-27 00:00:00 UTC));
        assert_eq!(now.0.offset(), UtcOffset::UTC);
        assert!(Now::parse_rfc3339("2026-06-27").is_err());
    }
}

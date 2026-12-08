//! The actor convention (SPEC §7).

use std::fmt;

use serde::{Serialize, Serializer};

/// The scheme of a `<scheme>:<id>` actor.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ActorScheme {
    /// `human:` — a person. The only scheme that yields human-reviewed trust.
    Human,
    /// `team:` — a group of people (machine-confirmed at most).
    Team,
    /// `process:` — an automated process.
    Process,
    /// Any other scheme; treated as non-human.
    Other(String),
}

impl ActorScheme {
    fn parse(scheme: &str) -> Self {
        match scheme {
            "human" => Self::Human,
            "team" => Self::Team,
            "process" => Self::Process,
            other => Self::Other(other.to_owned()),
        }
    }

    /// The scheme name without the colon.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Human => "human",
            Self::Team => "team",
            Self::Process => "process",
            Self::Other(other) => other,
        }
    }
}

/// An actor string (SPEC §7).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Actor {
    /// `<scheme>:<id>`.
    Scoped {
        /// The scheme.
        scheme: ActorScheme,
        /// The opaque id.
        id: String,
    },
    /// `<producer>/<version>` for agents and tools.
    Tool {
        /// The producer name.
        producer: String,
        /// The version.
        version: String,
    },
    /// A non-empty value that follows neither form; kept verbatim (SPEC §11.2 rule 4).
    Unstructured(String),
}

impl Actor {
    /// Classify an actor string. Scheme matching is exact and case-sensitive, so
    /// `Human:x` is not a human actor (the safe direction for trust).
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        let value = raw.trim();
        let colon = value.find(':');
        let slash = value.find('/');
        if let Some(c) = colon
            && slash.is_none_or(|s| c < s)
        {
            let (scheme, id) = (&value[..c], &value[c + 1..]);
            if is_scheme(scheme) && !id.is_empty() {
                return Self::Scoped {
                    scheme: ActorScheme::parse(scheme),
                    id: id.to_owned(),
                };
            }
        }
        if let Some((producer, version)) = value.split_once('/')
            && !producer.is_empty()
            && !version.is_empty()
        {
            return Self::Tool {
                producer: producer.to_owned(),
                version: version.to_owned(),
            };
        }
        Self::Unstructured(value.to_owned())
    }

    /// `true` only for the `human:` scheme (SPEC §5.3, §7).
    #[must_use]
    pub fn is_human(&self) -> bool {
        matches!(
            self,
            Self::Scoped {
                scheme: ActorScheme::Human,
                ..
            }
        )
    }
}

fn is_scheme(scheme: &str) -> bool {
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.' | '_'))
}

impl fmt::Display for Actor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Scoped { scheme, id } => write!(f, "{}:{id}", scheme.as_str()),
            Self::Tool { producer, version } => write!(f, "{producer}/{version}"),
            Self::Unstructured(raw) => f.write_str(raw),
        }
    }
}

impl Serialize for Actor {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_actor_forms() {
        assert!(Actor::parse("human:ahormati").is_human());
        assert_eq!(
            Actor::parse("team:finance-fpa"),
            Actor::Scoped {
                scheme: ActorScheme::Team,
                id: "finance-fpa".into()
            }
        );
        assert!(!Actor::parse("team:finance-fpa").is_human());
        assert!(!Actor::parse("process:nightly").is_human());
        assert!(!Actor::parse("Human:x").is_human());
        assert_eq!(
            Actor::parse("reference_agent/gemini-2.5-pro"),
            Actor::Tool {
                producer: "reference_agent".into(),
                version: "gemini-2.5-pro".into()
            }
        );
        assert_eq!(
            Actor::parse("robot:x"),
            Actor::Scoped {
                scheme: ActorScheme::Other("robot".into()),
                id: "x".into()
            }
        );
        assert_eq!(Actor::parse("alice"), Actor::Unstructured("alice".into()));
        assert_eq!(Actor::parse("human:"), Actor::Unstructured("human:".into()));
        assert_eq!(Actor::parse("human:x").to_string(), "human:x");
    }
}

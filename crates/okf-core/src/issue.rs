//! Structured problems found while parsing a bundle file.
//!
//! Parsing is best-effort (SPEC §11.2): an issue never stops the parser. Each issue
//! names its kind, the 1-based line in the file when known, and the frontmatter
//! field it concerns, so `okf-lint` can map issues to diagnostics without re-parsing.

use serde::Serialize;

/// What kind of problem a [`ParseIssue`] reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ParseIssueKind {
    /// Frontmatter is not valid YAML, or the opening `---` has no closing `---` (SPEC §4).
    YamlSyntaxError,
    /// Frontmatter parses but is not a mapping (SPEC §4).
    YamlNotMapping,
    /// A mapping repeats a key (SPEC §4). The last value wins.
    DuplicateYamlKey,
    /// A node uses a non-core YAML tag such as `!foo` (SPEC §4).
    CustomYamlTag,
    /// A subdirectory `index.md` has frontmatter (SPEC §8).
    SubdirIndexHasFrontmatter,
    /// A `log.md` has frontmatter (SPEC §9).
    LogHasFrontmatter,
    /// A `log.md` level-2 heading is not a `YYYY-MM-DD` date (SPEC §9).
    LogInvalidDateHeading,
    /// A timestamp key is neither an RFC 3339 date-time with offset nor a full-date (SPEC §5).
    InvalidTimestamp,
    /// A family entry lacks a REQUIRED key and is ignored (SPEC §11.2 rule 3).
    MissingRequiredFamilyKey,
    /// A defined key has a value of the wrong YAML shape (e.g. a mapping where a string belongs).
    UnexpectedFieldShape,
    /// An `Attested Computation` concept has no `runtime` (SPEC §10.2).
    AttestedComputationMissingRuntime,
}

/// One problem found while parsing a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ParseIssue {
    /// The kind of problem.
    pub kind: ParseIssueKind,
    /// 1-based line in the whole file, when known.
    pub line: Option<usize>,
    /// Dotted frontmatter field path (e.g. `verified[1].at`), when the issue concerns one.
    pub field: Option<String>,
    /// Human-readable detail.
    pub message: String,
}

impl ParseIssue {
    pub(crate) fn new(
        kind: ParseIssueKind,
        line: Option<usize>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            line,
            field: None,
            message: message.into(),
        }
    }

    pub(crate) fn for_field(
        kind: ParseIssueKind,
        line: Option<usize>,
        field: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            line,
            field: Some(field.into()),
            message: message.into(),
        }
    }
}

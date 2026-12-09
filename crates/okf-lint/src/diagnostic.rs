//! Diagnostic, option, and report types.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::ops::Range;

use okf_core::author::apply_byte_replacements;
use okf_core::{BundleRelPath, CoreError};
use serde::{Serialize, Serializer};

/// How serious a diagnostic is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// A SPEC conformance violation; always fails the run.
    Error,
    /// Freshness, lifecycle, graph, or interop advice; fails only under `strict`.
    Warning,
}

/// A lint rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RuleCode {
    /// Frontmatter is not a valid YAML 1.2 mapping, or a field has the wrong shape (SPEC §4).
    Okf001,
    /// A reserved file (`index.md`, `log.md`) breaks its rules (SPEC §8, §9).
    Okf002,
    /// A timestamp is not RFC 3339 with offset nor a full-date (SPEC §5).
    Okf003,
    /// A family entry lacks a REQUIRED key (SPEC §5, §11.2).
    Okf004,
    /// A link or path field climbs above the bundle root (SPEC §6).
    Okf005,
    /// An Attested Computation lacks `runtime` or its computation (SPEC §10.2–§10.3).
    Okf006,
    /// A concept is past its `stale_after` (SPEC §5.5).
    Okf101,
    /// `status: deprecated` / `superseded_by` hygiene (SPEC §5.4).
    Okf102,
    /// A footnote reference has no matching `sources[].id` (SPEC §4.2, §5.1).
    Okf103,
    /// An in-bundle link or path field points at nothing or has unencoded whitespace (SPEC §6).
    Okf104,
    /// A non-reserved `.md` file is not a concept (SPEC §3.2 rule 2).
    Okf105,
    /// Two paths differ only by case (SPEC §6).
    Okf106,
    /// An Obsidian `[[wikilink]]` in a concept body (SPEC §6.1).
    Obs201,
}

impl RuleCode {
    /// Every rule, in code order.
    pub const ALL: [Self; 13] = [
        Self::Okf001,
        Self::Okf002,
        Self::Okf003,
        Self::Okf004,
        Self::Okf005,
        Self::Okf006,
        Self::Okf101,
        Self::Okf102,
        Self::Okf103,
        Self::Okf104,
        Self::Okf105,
        Self::Okf106,
        Self::Obs201,
    ];

    /// The code as printed, e.g. `OKF001`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Okf001 => "OKF001",
            Self::Okf002 => "OKF002",
            Self::Okf003 => "OKF003",
            Self::Okf004 => "OKF004",
            Self::Okf005 => "OKF005",
            Self::Okf006 => "OKF006",
            Self::Okf101 => "OKF101",
            Self::Okf102 => "OKF102",
            Self::Okf103 => "OKF103",
            Self::Okf104 => "OKF104",
            Self::Okf105 => "OKF105",
            Self::Okf106 => "OKF106",
            Self::Obs201 => "OBS201",
        }
    }

    /// The fixed severity of the rule.
    #[must_use]
    pub fn severity(self) -> Severity {
        match self {
            Self::Okf001
            | Self::Okf002
            | Self::Okf003
            | Self::Okf004
            | Self::Okf005
            | Self::Okf006 => Severity::Error,
            Self::Okf101
            | Self::Okf102
            | Self::Okf103
            | Self::Okf104
            | Self::Okf105
            | Self::Okf106
            | Self::Obs201 => Severity::Warning,
        }
    }
}

impl fmt::Display for RuleCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for RuleCode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// A lossless byte-range rewrite that `okf lint --fix` may apply.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct FixEdit {
    /// Byte range in the whole file (frontmatter included).
    pub byte_range: Range<usize>,
    /// Text that replaces the range.
    pub replacement: String,
}

impl Ord for FixEdit {
    fn cmp(&self, other: &Self) -> Ordering {
        (
            self.byte_range.start,
            self.byte_range.end,
            &self.replacement,
        )
            .cmp(&(
                other.byte_range.start,
                other.byte_range.end,
                &other.replacement,
            ))
    }
}

impl PartialOrd for FixEdit {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// One finding.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct Diagnostic {
    /// The file the finding is about.
    pub path: BundleRelPath,
    /// 1-based line in the whole file, when known.
    pub line: Option<usize>,
    /// Dotted frontmatter field (e.g. `sources[0].resource`), when the finding concerns one.
    pub field: Option<String>,
    /// The rule.
    pub code: RuleCode,
    /// The rule's severity.
    pub severity: Severity,
    /// Human-readable detail.
    pub message: String,
    /// A lossless rewrite, when one exists.
    pub fix: Option<FixEdit>,
}

impl Diagnostic {
    pub(crate) fn new(
        path: &BundleRelPath,
        line: Option<usize>,
        code: RuleCode,
        message: impl Into<String>,
    ) -> Self {
        Self {
            path: path.clone(),
            line,
            field: None,
            code,
            severity: code.severity(),
            message: message.into(),
            fix: None,
        }
    }

    pub(crate) fn with_field(mut self, field: Option<impl Into<String>>) -> Self {
        self.field = field.map(Into::into);
        self
    }

    pub(crate) fn with_fix(mut self, fix: Option<FixEdit>) -> Self {
        self.fix = fix;
        self
    }
}

/// Sorted by `(path, line, code)`, then the remaining fields so the order is total.
impl Ord for Diagnostic {
    fn cmp(&self, other: &Self) -> Ordering {
        (&self.path, self.line, self.code)
            .cmp(&(&other.path, other.line, other.code))
            .then_with(|| self.field.cmp(&other.field))
            .then_with(|| self.message.cmp(&other.message))
            .then_with(|| self.severity.cmp(&other.severity))
            .then_with(|| self.fix.cmp(&other.fix))
    }
}

impl PartialOrd for Diagnostic {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Caller-supplied lint configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LintOptions {
    /// Files exempt from `OKF105` (e.g. matched by `.okf.toml` `ignore_globs`).
    pub ignored_paths: BTreeSet<BundleRelPath>,
    /// Warnings fail the run.
    pub strict: bool,
    /// Stale concepts (`OKF101`) fail the run.
    pub fail_on_stale: bool,
}

/// Counts over a report.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct LintSummary {
    /// Diagnostics with [`Severity::Error`].
    pub error_count: usize,
    /// Diagnostics with [`Severity::Warning`].
    pub warning_count: usize,
    /// `OKF101` diagnostics.
    pub stale_count: usize,
    /// Diagnostics that carry a [`FixEdit`].
    pub fixable_count: usize,
}

impl LintSummary {
    fn of(diagnostics: &[Diagnostic]) -> Self {
        let count =
            |pred: &dyn Fn(&Diagnostic) -> bool| diagnostics.iter().filter(|d| pred(d)).count();
        Self {
            error_count: count(&|d| d.severity == Severity::Error),
            warning_count: count(&|d| d.severity == Severity::Warning),
            stale_count: count(&|d| d.code == RuleCode::Okf101),
            fixable_count: count(&|d| d.fix.is_some()),
        }
    }
}

/// The result of linting a bundle.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LintReport {
    /// Findings, sorted.
    pub diagnostics: Vec<Diagnostic>,
    /// Counts over `diagnostics`.
    pub summary: LintSummary,
}

impl LintReport {
    /// Sort and deduplicate `diagnostics`, then count them.
    #[must_use]
    pub fn from_diagnostics(mut diagnostics: Vec<Diagnostic>) -> Self {
        diagnostics.sort();
        diagnostics.dedup();
        let summary = LintSummary::of(&diagnostics);
        Self {
            diagnostics,
            summary,
        }
    }

    /// Whether the run should exit non-zero.
    #[must_use]
    pub fn should_fail(&self, options: &LintOptions) -> bool {
        let s = &self.summary;
        s.error_count > 0
            || (options.strict && s.warning_count > 0)
            || (options.fail_on_stale && s.stale_count > 0)
    }

    /// Every fix, grouped by file, in byte order.
    #[must_use]
    pub fn fix_plan(&self) -> BTreeMap<BundleRelPath, Vec<(Range<usize>, String)>> {
        let mut plan: BTreeMap<BundleRelPath, Vec<(Range<usize>, String)>> = BTreeMap::new();
        for diagnostic in &self.diagnostics {
            if let Some(fix) = &diagnostic.fix {
                plan.entry(diagnostic.path.clone())
                    .or_default()
                    .push((fix.byte_range.clone(), fix.replacement.clone()));
            }
        }
        for edits in plan.values_mut() {
            edits.sort_by_key(|(range, _)| (range.start, range.end));
        }
        plan
    }

    /// Apply this report's fixes for `path` to `raw` (the file content the report was built from).
    /// Returns `Ok(None)` when the file has no fixes.
    ///
    /// # Errors
    /// Returns [`CoreError::InvalidEdit`] if a fix range does not fit `raw`.
    pub fn apply_fixes_for_file(
        &self,
        path: &BundleRelPath,
        raw: &str,
    ) -> Result<Option<String>, CoreError> {
        match self.fix_plan().get(path) {
            Some(edits) => apply_byte_replacements(raw, edits).map(Some),
            None => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> BundleRelPath {
        BundleRelPath::new(s).unwrap()
    }

    fn fixable(path: &str, range: Range<usize>, replacement: &str) -> Diagnostic {
        Diagnostic::new(&p(path), Some(1), RuleCode::Obs201, "w").with_fix(Some(FixEdit {
            byte_range: range,
            replacement: replacement.into(),
        }))
    }

    #[test]
    fn report_sorts_dedups_and_counts() {
        let report = LintReport::from_diagnostics(vec![
            fixable("b.md", 4..6, "y"),
            Diagnostic::new(&p("b.md"), None, RuleCode::Okf106, "case"),
            fixable("b.md", 0..2, "x"),
            fixable("b.md", 0..2, "x"),
            Diagnostic::new(&p("a.md"), Some(9), RuleCode::Okf001, "yaml"),
        ]);
        let keys: Vec<_> = report
            .diagnostics
            .iter()
            .map(|d| (d.path.as_str(), d.line, d.code))
            .collect();
        assert_eq!(
            keys,
            vec![
                ("a.md", Some(9), RuleCode::Okf001),
                ("b.md", None, RuleCode::Okf106),
                ("b.md", Some(1), RuleCode::Obs201),
                ("b.md", Some(1), RuleCode::Obs201),
            ]
        );
        assert_eq!(
            report.summary,
            LintSummary {
                error_count: 1,
                warning_count: 3,
                stale_count: 0,
                fixable_count: 2,
            }
        );
        assert_eq!(
            report.fix_plan()[&p("b.md")],
            vec![(0..2, "x".to_owned()), (4..6, "y".to_owned())]
        );
        assert_eq!(
            report.apply_fixes_for_file(&p("b.md"), "ab--cd").unwrap(),
            Some("x--y".to_owned())
        );
        assert!(matches!(
            report.apply_fixes_for_file(&p("b.md"), "ab"),
            Err(CoreError::InvalidEdit(_))
        ));
    }
}

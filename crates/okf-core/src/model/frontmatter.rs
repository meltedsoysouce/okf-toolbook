//! Typed OKF v0.3 frontmatter, extracted leniently from a [`YamlNode`] (SPEC §4, §5, §8.1, §10, §11.2).
//!
//! Extraction never fails. Null, empty strings, and empty lists are absent; one
//! item stands for a one-item list; entries that lack a REQUIRED key are dropped;
//! and every deviation is recorded as a [`ParseIssue`].

use serde::Serialize;

use super::actor::Actor;
use super::lifecycle::{Freshness, LifecycleStatus};
use super::timestamp::{Now, OkfTimestamp, TimestampField};
use super::trust::TrustTier;
use crate::issue::{ParseIssue, ParseIssueKind};
use crate::yaml::{ScalarKind, YamlNode};

/// The `type` value of an attested computation (SPEC §10.1).
pub const ATTESTED_COMPUTATION_TYPE: &str = "Attested Computation";

/// One `sources` entry (SPEC §5.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SourceEntry {
    /// Footnote join key.
    pub id: Option<String>,
    /// REQUIRED: URL, bundle path, or scope descriptor.
    pub resource: String,
    /// Label for humans.
    pub title: Option<String>,
    /// Who made the source.
    pub author: Option<Actor>,
    /// Uses during the usage window.
    pub usage_count: Option<u64>,
    /// When the source last changed.
    pub last_modified: Option<TimestampField>,
    /// Entry-specific usage window.
    pub usage_window: Option<UsageWindow>,
    /// 1-based file line of the entry.
    pub line: usize,
}

/// The `{ from, to }` range for `usage_count` (SPEC §5.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UsageWindow {
    /// Start of the window.
    pub from: Option<TimestampField>,
    /// End of the window.
    pub to: Option<TimestampField>,
}

/// `generated` (SPEC §5.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GeneratedMeta {
    /// REQUIRED actor. Kept as `None` when missing so `at` still bounds trust.
    pub by: Option<Actor>,
    /// Last meaningful change.
    pub at: Option<TimestampField>,
    /// 1-based file line.
    pub line: usize,
}

/// One valid `verified` event (SPEC §5.2). Events without a valid `by` and `at` are dropped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VerifiedEvent {
    /// Who verified.
    pub by: Actor,
    /// When.
    pub at: OkfTimestamp,
    /// 1-based file line of the event.
    pub line: usize,
}

/// One `parameters` entry (SPEC §10.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ParameterSpec {
    /// REQUIRED name.
    pub name: String,
    /// REQUIRED runtime type (`type` key).
    pub param_type: String,
    /// Defaults to `false`.
    pub required: bool,
}

/// `executor` (SPEC §10.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExecutorSpec {
    /// Path to run instructions or code.
    pub resource: Option<String>,
    /// Field names a run must return.
    pub receipt: Vec<String>,
}

/// `attester` (SPEC §10.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AttesterSpec {
    /// Path to deterministic attester code.
    pub resource: Option<String>,
}

/// Bundle metadata in the bundle-root `index.md` (SPEC §8.1).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct RootIndexMeta {
    /// Declared OKF version, e.g. `"0.3"`.
    pub okf_version: Option<String>,
    /// Bundle display name.
    pub title: Option<String>,
    /// One sentence about scope.
    pub description: Option<String>,
    /// SPDX expression or path.
    pub license: Option<String>,
}

/// The frontmatter of a concept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConceptFrontmatter {
    /// REQUIRED non-empty `type`.
    pub type_name: String,
    /// Display name.
    pub title: Option<String>,
    /// One-line summary.
    pub description: Option<String>,
    /// Canonical URI of the underlying asset (path field).
    pub resource: Option<String>,
    /// Tags; a scalar is one tag and is never split at commas.
    pub tags: Vec<String>,
    /// Provenance.
    pub sources: Vec<SourceEntry>,
    /// Shared usage window for `sources`.
    pub usage_window: Option<UsageWindow>,
    /// How the content was made.
    pub generated: Option<GeneratedMeta>,
    /// Valid verification events (all, including non-current ones).
    pub verified: Vec<VerifiedEvent>,
    /// Lifecycle status; absent means stable.
    pub status: LifecycleStatus,
    /// Replacement concept path (path field).
    pub superseded_by: Option<String>,
    /// Freshness deadline.
    pub stale_after: Option<TimestampField>,
    /// Attested computation runtime.
    pub runtime: Option<String>,
    /// Attested computation parameters.
    pub parameters: Vec<ParameterSpec>,
    /// Path to the computation file.
    pub computation: Option<String>,
    /// How to run the computation.
    pub executor: Option<ExecutorSpec>,
    /// The deterministic check.
    pub attester: Option<AttesterSpec>,
}

impl ConceptFrontmatter {
    /// Extract a concept frontmatter. Returns `None` when `type` is absent or empty
    /// (the file is then not a concept, SPEC §3.2).
    pub(crate) fn extract(root: &YamlNode, issues: &mut Vec<ParseIssue>) -> Option<Self> {
        let mut x = Extractor { issues };
        let type_name = x.text(root, "type")?;
        let frontmatter = Self {
            title: x.text(root, "title"),
            description: x.text(root, "description"),
            resource: x.text(root, "resource"),
            tags: Extractor::list(root, "tags")
                .into_iter()
                .filter_map(|(field, node)| x.scalar_text(node, &field))
                .collect(),
            sources: x.sources(root),
            usage_window: root
                .get_present("usage_window")
                .and_then(|node| x.usage_window(node, "usage_window")),
            generated: x.generated(root),
            verified: x.verified(root),
            status: LifecycleStatus::parse(x.text(root, "status").as_deref()),
            superseded_by: x.text(root, "superseded_by"),
            stale_after: x.timestamp(root, "stale_after", "stale_after"),
            runtime: x.text(root, "runtime"),
            parameters: x.parameters(root),
            computation: x.text(root, "computation"),
            executor: x.executor(root),
            attester: x.attester(root),
            type_name,
        };
        if frontmatter.is_attested_computation() && frontmatter.runtime.is_none() {
            x.issues.push(ParseIssue::for_field(
                ParseIssueKind::AttestedComputationMissingRuntime,
                Some(root.line),
                "runtime",
                "`type: Attested Computation` requires `runtime` (SPEC §10.2)",
            ));
        }
        Some(frontmatter)
    }

    /// Whether `type` is `Attested Computation`.
    #[must_use]
    pub fn is_attested_computation(&self) -> bool {
        self.type_name == ATTESTED_COMPUTATION_TYPE
    }

    /// Trust tier from current verification events (SPEC §5.3).
    #[must_use]
    pub fn trust_tier(&self) -> TrustTier {
        TrustTier::compute(self.generated.as_ref(), &self.verified)
    }

    /// Freshness at `now` (SPEC §5.5).
    #[must_use]
    pub fn freshness(&self, now: Now) -> Freshness {
        Freshness::evaluate(self.stale_after.as_ref(), now)
    }

    /// The `sources[].id` values, for footnote checks.
    pub fn source_ids(&self) -> impl Iterator<Item = &str> {
        self.sources
            .iter()
            .filter_map(|source| source.id.as_deref())
    }
}

impl RootIndexMeta {
    pub(crate) fn extract(root: &YamlNode, issues: &mut Vec<ParseIssue>) -> Self {
        let mut x = Extractor { issues };
        Self {
            okf_version: x.text(root, "okf_version"),
            title: x.text(root, "title"),
            description: x.text(root, "description"),
            license: x.text(root, "license"),
        }
    }
}

struct Extractor<'a> {
    issues: &'a mut Vec<ParseIssue>,
}

impl Extractor<'_> {
    fn shape(&mut self, node: &YamlNode, field: &str, expected: &str) {
        self.issues.push(ParseIssue::for_field(
            ParseIssueKind::UnexpectedFieldShape,
            Some(node.line),
            field,
            format!(
                "`{field}` should be {expected}, found a {}",
                node.shape_name()
            ),
        ));
    }

    fn missing(&mut self, line: usize, field: &str, message: &str) {
        self.issues.push(ParseIssue::for_field(
            ParseIssueKind::MissingRequiredFamilyKey,
            Some(line),
            field,
            message,
        ));
    }

    /// A present scalar as text; other shapes are reported and ignored.
    fn scalar_text(&mut self, node: &YamlNode, field: &str) -> Option<String> {
        if node.is_absent() {
            return None;
        }
        if let Some(text) = node.as_text() {
            return Some(text.to_owned());
        }
        self.shape(node, field, "a string");
        None
    }

    fn text(&mut self, parent: &YamlNode, key: &str) -> Option<String> {
        let node = parent.get_present(key)?;
        self.scalar_text(node, key)
    }

    fn sub_text(&mut self, parent: &YamlNode, key: &str, path: &str) -> Option<String> {
        let node = parent.get_present(key)?;
        self.scalar_text(node, &format!("{path}.{key}"))
    }

    /// A list key; a single non-sequence item is a one-item list. Absent items are skipped.
    fn list<'n>(parent: &'n YamlNode, key: &str) -> Vec<(String, &'n YamlNode)> {
        let Some(node) = parent.get_present(key) else {
            return Vec::new();
        };
        match node.as_sequence() {
            Some(items) => items
                .iter()
                .enumerate()
                .filter(|(_, item)| !item.is_absent())
                .map(|(i, item)| (format!("{key}[{i}]"), item))
                .collect(),
            None => vec![(key.to_owned(), node)],
        }
    }

    fn timestamp(&mut self, parent: &YamlNode, key: &str, path: &str) -> Option<TimestampField> {
        let node = parent.get_present(key)?;
        let field = match node.as_text() {
            Some(text) => TimestampField::parse(text),
            None => TimestampField::Malformed {
                raw: format!("<{}>", node.shape_name()),
            },
        };
        if let TimestampField::Malformed { raw } = &field {
            self.issues.push(ParseIssue::for_field(
                ParseIssueKind::InvalidTimestamp,
                Some(node.line),
                path,
                format!(
                    "`{path}` value {raw:?} is not an RFC 3339 date-time with offset or a YYYY-MM-DD date (SPEC §5)"
                ),
            ));
        }
        Some(field)
    }

    fn mapping<'n>(&mut self, node: &'n YamlNode, field: &str) -> Option<&'n YamlNode> {
        if node.as_mapping().is_some() {
            Some(node)
        } else {
            self.shape(node, field, "a mapping");
            None
        }
    }

    fn usage_window(&mut self, node: &YamlNode, path: &str) -> Option<UsageWindow> {
        let node = self.mapping(node, path)?;
        Some(UsageWindow {
            from: self.timestamp(node, "from", &format!("{path}.from")),
            to: self.timestamp(node, "to", &format!("{path}.to")),
        })
    }

    fn sources(&mut self, root: &YamlNode) -> Vec<SourceEntry> {
        let mut out = Vec::new();
        for (path, item) in Self::list(root, "sources") {
            let Some(item) = self.mapping(item, &path) else {
                continue;
            };
            let Some(resource) = self.sub_text(item, "resource", &path) else {
                self.missing(
                    item.line,
                    &format!("{path}.resource"),
                    "`sources` entry without `resource` is ignored (SPEC §5.1)",
                );
                continue;
            };
            let usage_count = item.get_present("usage_count").and_then(|node| {
                match node.as_scalar().map(|s| s.kind) {
                    Some(ScalarKind::Int(n)) if n >= 0 => u64::try_from(n).ok(),
                    _ => {
                        self.shape(
                            node,
                            &format!("{path}.usage_count"),
                            "a non-negative integer",
                        );
                        None
                    }
                }
            });
            out.push(SourceEntry {
                id: self.sub_text(item, "id", &path),
                title: self.sub_text(item, "title", &path),
                author: self
                    .sub_text(item, "author", &path)
                    .map(|a| Actor::parse(&a)),
                usage_count,
                last_modified: self.timestamp(
                    item,
                    "last_modified",
                    &format!("{path}.last_modified"),
                ),
                usage_window: item
                    .get_present("usage_window")
                    .and_then(|node| self.usage_window(node, &format!("{path}.usage_window"))),
                resource,
                line: item.line,
            });
        }
        out
    }

    fn generated(&mut self, root: &YamlNode) -> Option<GeneratedMeta> {
        let node = root.get_present("generated")?;
        let node = self.mapping(node, "generated")?;
        let by = self
            .sub_text(node, "by", "generated")
            .map(|a| Actor::parse(&a));
        if by.is_none() {
            self.missing(
                node.line,
                "generated.by",
                "`generated` requires `by` (SPEC §5.2)",
            );
        }
        Some(GeneratedMeta {
            by,
            at: self.timestamp(node, "at", "generated.at"),
            line: node.line,
        })
    }

    fn verified(&mut self, root: &YamlNode) -> Vec<VerifiedEvent> {
        let mut out = Vec::new();
        for (path, item) in Self::list(root, "verified") {
            let Some(item) = self.mapping(item, &path) else {
                continue;
            };
            let by = self.sub_text(item, "by", &path);
            let at = self.timestamp(item, "at", &format!("{path}.at"));
            match (by, at) {
                (Some(by), Some(TimestampField::Valid { value })) => out.push(VerifiedEvent {
                    by: Actor::parse(&by),
                    at: value,
                    line: item.line,
                }),
                // Malformed `at` was already reported as InvalidTimestamp.
                (Some(_), Some(TimestampField::Malformed { .. })) => {}
                (by, _) => {
                    let missing = if by.is_none() { "by" } else { "at" };
                    self.missing(
                        item.line,
                        &format!("{path}.{missing}"),
                        "`verified` event without both `by` and `at` is ignored (SPEC §5.2)",
                    );
                }
            }
        }
        out
    }

    fn parameters(&mut self, root: &YamlNode) -> Vec<ParameterSpec> {
        let mut out = Vec::new();
        for (path, item) in Self::list(root, "parameters") {
            let Some(item) = self.mapping(item, &path) else {
                continue;
            };
            let name = self.sub_text(item, "name", &path);
            let param_type = self.sub_text(item, "type", &path);
            let required = item.get_present("required").is_some_and(|node| {
                if let Some(ScalarKind::Bool(b)) = node.as_scalar().map(|s| s.kind) {
                    b
                } else {
                    self.shape(node, &format!("{path}.required"), "a boolean");
                    false
                }
            });
            match (name, param_type) {
                (Some(name), Some(param_type)) => out.push(ParameterSpec {
                    name,
                    param_type,
                    required,
                }),
                (name, _) => {
                    let missing = if name.is_none() { "name" } else { "type" };
                    self.missing(
                        item.line,
                        &format!("{path}.{missing}"),
                        "`parameters` entry requires `name` and `type` (SPEC §10.2)",
                    );
                }
            }
        }
        out
    }

    fn executor(&mut self, root: &YamlNode) -> Option<ExecutorSpec> {
        let node = root.get_present("executor")?;
        let node = self.mapping(node, "executor")?;
        let receipt = Self::list(node, "receipt")
            .into_iter()
            .filter_map(|(field, item)| self.scalar_text(item, &format!("executor.{field}")))
            .collect();
        Some(ExecutorSpec {
            resource: self.sub_text(node, "resource", "executor"),
            receipt,
        })
    }

    fn attester(&mut self, root: &YamlNode) -> Option<AttesterSpec> {
        let node = root.get_present("attester")?;
        let node = self.mapping(node, "attester")?;
        Some(AttesterSpec {
            resource: self.sub_text(node, "resource", "attester"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::yaml::load_yaml;

    fn extract(yaml: &str) -> (Option<ConceptFrontmatter>, Vec<ParseIssue>) {
        let root = load_yaml(yaml, 2).root.unwrap();
        let mut issues = Vec::new();
        (ConceptFrontmatter::extract(&root, &mut issues), issues)
    }

    #[test]
    fn single_items_are_lists_and_tags_are_not_split() {
        let (fm, issues) = extract(
            "type: Metric\ntags: a, b\nverified: { by: \"human:x\", at: \"2026-01-01T00:00:00Z\" }\nparameters: { name: year, type: integer, required: true }\nsources: { resource: https://x }\n",
        );
        assert!(issues.is_empty(), "{issues:?}");
        let fm = fm.unwrap();
        assert_eq!(fm.tags, vec!["a, b".to_owned()]);
        assert_eq!(fm.verified.len(), 1);
        assert_eq!(fm.parameters[0].name, "year");
        assert!(fm.parameters[0].required);
        assert_eq!(fm.sources[0].resource, "https://x");
    }

    #[test]
    fn null_empty_and_empty_list_are_absent() {
        let (fm, issues) =
            extract("type: Metric\ntitle: \"\"\nstatus:\ntags: []\nstale_after: ~\nverified: []\n");
        assert!(issues.is_empty(), "{issues:?}");
        let fm = fm.unwrap();
        assert_eq!(fm.title, None);
        assert_eq!(fm.status, LifecycleStatus::Stable);
        assert!(fm.tags.is_empty() && fm.verified.is_empty());
        assert_eq!(fm.stale_after, None);
    }

    #[test]
    fn missing_or_empty_type_is_not_a_concept() {
        assert!(extract("title: x\n").0.is_none());
        assert!(extract("type: \"\"\n").0.is_none());
    }

    #[test]
    fn incomplete_family_entries_are_dropped_with_issues() {
        let (fm, issues) = extract(
            "type: Metric\nverified:\n  - { by: \"human:x\" }\n  - { by: \"human:y\", at: \"2026-06-25T09:00:00\" }\nsources:\n  - { id: a }\ngenerated: { at: \"2026-01-01T00:00:00Z\" }\n",
        );
        let fm = fm.unwrap();
        assert!(fm.verified.is_empty(), "{:?}", fm.verified);
        assert!(fm.sources.is_empty(), "{:?}", fm.sources);
        assert!(fm.generated.is_some());
        let kinds: Vec<_> = issues
            .iter()
            .map(|i| (i.kind, i.field.clone().unwrap()))
            .collect();
        assert!(kinds.contains(&(
            ParseIssueKind::MissingRequiredFamilyKey,
            "verified[0].at".into()
        )));
        assert!(kinds.contains(&(ParseIssueKind::InvalidTimestamp, "verified[1].at".into())));
        assert!(kinds.contains(&(
            ParseIssueKind::MissingRequiredFamilyKey,
            "sources[0].resource".into()
        )));
        assert!(kinds.contains(&(
            ParseIssueKind::MissingRequiredFamilyKey,
            "generated.by".into()
        )));
    }

    #[test]
    fn attested_computation_without_runtime_is_reported() {
        let (fm, issues) = extract("type: Attested Computation\n");
        assert!(fm.unwrap().is_attested_computation());
        assert_eq!(
            issues[0].kind,
            ParseIssueKind::AttestedComputationMissingRuntime
        );
    }

    #[test]
    fn root_meta_keeps_unquoted_version_text() {
        let root = load_yaml("okf_version: 0.3\ntitle: Acme\n", 2)
            .root
            .unwrap();
        let meta = RootIndexMeta::extract(&root, &mut Vec::new());
        assert_eq!(meta.okf_version.as_deref(), Some("0.3"));
    }
}
